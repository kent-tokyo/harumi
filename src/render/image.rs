//! Image XObjects and inline images (§8.9): decoding filters, colour
//! conversion, masks and drawing.

use std::sync::Arc;

use crate::codec::samples::{self, Request, Samples, expand_inline, filters_of};
use lopdf::{Dictionary, Object, ObjectId, Stream};
use tiny_skia::{Color, FilterQuality, IntSize, Mask, Paint, Pixmap, PixmapPaint, Rect, Transform};

use super::color::ColorSpace;
use super::interp::{Frame, PaintSrc, Renderer};
use super::obj::{Res, Resources, num_array};
use super::{ImageFilter, ImageRequest};

impl<'a> Renderer<'a> {
    /// Decode an image stream to samples (after all filters).
    pub(crate) fn decode_samples(
        &mut self,
        dict: &Dictionary,
        content: &[u8],
        op: &str,
    ) -> Option<Samples> {
        let decoder = self.image_decoder;
        let mut external = |request: &Request| {
            let filter = match request.filter {
                b"DCTDecode" => ImageFilter::Dct,
                b"JPXDecode" => ImageFilter::Jpx,
                _ => ImageFilter::Jbig2,
            };
            decoder?.decode(&ImageRequest {
                filter,
                data: request.data,
                jbig2_globals: request.jbig2_globals,
                width: request.width,
                height: request.height,
            })
        };
        match samples::decode(&self.res, dict, content, self.jpeg_shrink, &mut external) {
            Ok(s) => Some(s),
            Err(failure) => {
                self.warn(Some(op), failure.message);
                if failure.placeholder {
                    self.placeholder = true;
                }
                None
            }
        }
    }

    pub(crate) fn draw_image_xobject(
        &mut self,
        s: &'a Stream,
        id: Option<ObjectId>,
        frame: Frame<'a>,
    ) {
        self.draw_image(&s.dict, &s.content, id, frame, "Do");
    }

    pub(crate) fn draw_inline_image(&mut self, s: &Stream, frame: Frame<'a>) {
        let dict = expand_inline(&s.dict);
        self.draw_image(&dict, &s.content, None, frame, "BI");
    }

    fn draw_image(
        &mut self,
        dict: &Dictionary,
        content: &[u8],
        id: Option<ObjectId>,
        frame: Frame<'a>,
        op: &str,
    ) {
        if self.is_hidden() {
            return;
        }
        let res = self.res;
        let image_mask = matches!(
            dict.get(b"ImageMask").ok().and_then(|o| res.resolve(o)),
            Some(Object::Boolean(true))
        );
        let interpolate = matches!(
            dict.get(b"Interpolate").ok().and_then(|o| res.resolve(o)),
            Some(Object::Boolean(true))
        );
        let shrink = self.jpeg_shrink_for(dict);
        let key = id.map(|i| (i, shrink));
        let cached = key.and_then(|k| self.cache.image(k));
        let pixmap = match cached {
            Some(p) => p,
            None => {
                self.placeholder = false;
                self.jpeg_shrink = shrink;
                let built = if image_mask {
                    self.decode_samples(dict, content, op).map(|mut s| {
                        s.ncomp = 1;
                        stencil_pixmap(&s, dict, &res)
                    })
                } else {
                    self.decode_samples(dict, content, op)
                        .and_then(|s| self.color_pixmap(s, dict, frame.resources, op))
                };
                self.jpeg_shrink = 1;
                let built = match built.flatten() {
                    Some(p) => Arc::new(p),
                    None => {
                        if self.placeholder {
                            self.draw_placeholder();
                        }
                        return;
                    }
                };
                if let Some(k) = key {
                    self.cache.insert_image(k, built.clone());
                }
                built
            }
        };
        if image_mask {
            self.draw_stencil(&pixmap, interpolate);
        } else {
            self.draw_pixmap_unit(&pixmap, interpolate, self.gs.fill_alpha);
        }
    }

    /// How much a built-in JPEG decode may shrink this image: the largest
    /// of 8, 4 or 2 that keeps at least one image pixel per device pixel.
    fn jpeg_shrink_for(&self, dict: &Dictionary) -> u32 {
        let res = self.res;
        let is_dct = filters_of(&res, dict)
            .last()
            .is_some_and(|(n, _)| n.as_slice() == b"DCTDecode");
        if !is_dct {
            return 1;
        }
        let size = |key: &[u8]| dict.get(key).ok().and_then(|o| res.int(o)).unwrap_or(0) as f32;
        let (w, h) = (size(b"Width"), size(b"Height"));
        let ctm = self.gs.ctm;
        let dev_w = (ctm.sx * ctm.sx + ctm.ky * ctm.ky).sqrt();
        let dev_h = (ctm.kx * ctm.kx + ctm.sy * ctm.sy).sqrt();
        if !(dev_w.is_finite() && dev_h.is_finite()) {
            return 1;
        }
        [8, 4, 2]
            .into_iter()
            .find(|&k| w / k as f32 >= dev_w && h / k as f32 >= dev_h)
            .unwrap_or(1)
    }

    /// Grey box over the image's unit square (undecodable codecs).
    fn draw_placeholder(&mut self) {
        let Some(path) = Rect::from_xywh(0.0, 0.0, 1.0, 1.0).map(tiny_skia::PathBuilder::from_rect)
        else {
            return;
        };
        let paint = Paint {
            shader: tiny_skia::Shader::SolidColor(Color::from_rgba8(200, 200, 200, 255)),
            anti_alias: self.anti_alias,
            ..Paint::default()
        };
        let mask = self.mask();
        let ctm = self.gs.ctm;
        self.target.fill_path(
            &path,
            &paint,
            tiny_skia::FillRule::Winding,
            ctm,
            mask.as_deref(),
        );
    }

    /// Convert colour samples (with /Decode, /SMask, /Mask) to RGBA.
    fn color_pixmap(
        &mut self,
        mut s: Samples,
        dict: &Dictionary,
        resources: Resources<'a>,
        op: &str,
    ) -> Option<Option<Pixmap>> {
        let res = self.res;
        let cs = match dict.get(b"ColorSpace").ok() {
            Some(obj) => match ColorSpace::parse(&res, &resources, obj) {
                Some(cs) => cs,
                None => {
                    self.warn(Some(op), "unsupported image colour space; using DeviceGray");
                    ColorSpace::Gray
                }
            },
            None => s
                .codec_space
                .clone()
                .unwrap_or_else(|| ColorSpace::device_for(s.ncomp.max(1))),
        };
        let ncomp = if s.ncomp > 0 {
            s.ncomp
        } else {
            cs.n_comps().max(1)
        };
        s.ncomp = ncomp;
        let max = s.max();
        let indexed = matches!(cs, ColorSpace::Indexed { .. });
        let decode: Vec<[f32; 2]> = dict
            .get(b"Decode")
            .ok()
            .and_then(|o| num_array(&res, o))
            .filter(|v| v.len() >= ncomp * 2)
            .map(|v| v.chunks(2).map(|c| [c[0], c[1]]).collect())
            .unwrap_or_else(|| {
                (0..ncomp)
                    .map(|_| if indexed { [0.0, max] } else { [0.0, 1.0] })
                    .collect()
            });
        let (w, h) = (s.width as usize, s.height as usize);
        let mut rgba = vec![0u8; w * h * 4];

        // Colour-key masking: /Mask [min0 max0 ...] over raw samples.
        let color_key: Option<Vec<u32>> = match dict.get(b"Mask").ok().and_then(|o| res.resolve(o))
        {
            Some(Object::Array(a)) => a.iter().map(|o| res.int(o).map(|v| v as u32)).collect(),
            _ => None,
        };

        let to_u8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        // A lookup table for single-component images up to 8 bits.
        let lut: Option<Vec<[u8; 3]>> = (ncomp == 1 && s.bpc <= 8).then(|| {
            (0..=(max as u32))
                .map(|raw| {
                    let d = decode[0];
                    let v = d[0] + raw as f32 * (d[1] - d[0]) / max;
                    let c = cs.to_rgb(&[v]).unwrap_or([0.0, 0.0, 0.0]);
                    [to_u8(c[0]), to_u8(c[1]), to_u8(c[2])]
                })
                .collect()
        });
        let identity_decode = decode.iter().all(|d| d[0] == 0.0 && d[1] == 1.0);
        let stride = s.stride();
        let fast = s.bpc == 8 && color_key.is_none() && s.data.len() >= stride * h;
        let plain_rgb = identity_decode && ncomp == 3 && matches!(cs, ColorSpace::Rgb);
        if color_key.is_none()
            && let Some(lut) = &lut
        {
            // Single component up to 8 bits: one table lookup per pixel.
            let table: Vec<[u8; 4]> = lut.iter().map(|c| [c[0], c[1], c[2], 255]).collect();
            for_each_row(&mut rgba, w * 4, w, |row, y, out| {
                s.unpack_row(y, row);
                for (px, &v) in out.as_chunks_mut::<4>().0.iter_mut().zip(&*row) {
                    *px = table[v as usize];
                }
            });
        } else if fast && plain_rgb {
            for_each_row(&mut rgba, w * 4, 0, |_, y, out| {
                let row = s.data[y * stride..][..w * 3].as_chunks::<3>().0;
                for (px, c) in out.as_chunks_mut::<4>().0.iter_mut().zip(row) {
                    *px = [c[0], c[1], c[2], 255];
                }
            });
        } else {
            let mut comps = vec![0f32; ncomp];
            // Runs of one colour are common and the conversion is not cheap.
            let mut raw = vec![0u32; ncomp];
            let mut last_raw = vec![0u32; ncomp];
            let mut last_rgb = None;
            for y in 0..h {
                for x in 0..w {
                    let o = (y * w + x) * 4;
                    let rgb = if let Some(lut) = &lut {
                        lut[s.get(x, y, 0) as usize]
                    } else if s.bpc == 8 && plain_rgb {
                        [
                            s.get(x, y, 0) as u8,
                            s.get(x, y, 1) as u8,
                            s.get(x, y, 2) as u8,
                        ]
                    } else {
                        for (c, value) in raw.iter_mut().enumerate() {
                            *value = s.get(x, y, c);
                        }
                        match last_rgb {
                            Some(rgb) if raw == last_raw => rgb,
                            _ => {
                                for (c, slot) in comps.iter_mut().enumerate() {
                                    let d = decode[c];
                                    *slot = d[0] + raw[c] as f32 * (d[1] - d[0]) / max;
                                }
                                let c = cs.to_rgb(&comps).unwrap_or([0.0, 0.0, 0.0]);
                                let rgb = [to_u8(c[0]), to_u8(c[1]), to_u8(c[2])];
                                last_raw.copy_from_slice(&raw);
                                last_rgb = Some(rgb);
                                rgb
                            }
                        }
                    };
                    rgba[o..o + 3].copy_from_slice(&rgb);
                    rgba[o + 3] = 255;
                    if let Some(key) = &color_key {
                        let masked = (0..ncomp).all(|c| {
                            let v = s.get(x, y, c);
                            key.get(2 * c).is_some_and(|&lo| v >= lo)
                                && key.get(2 * c + 1).is_some_and(|&hi| v <= hi)
                        });
                        if masked {
                            rgba[o..o + 4].copy_from_slice(&[0, 0, 0, 0]);
                        }
                    }
                }
            }
        }

        // Soft mask or stencil mask.
        let alpha_src = dict
            .get(b"SMask")
            .ok()
            .and_then(|o| res.stream(o))
            .map(|m| (m, true))
            .or_else(|| {
                // A /Mask stream is a stencil (ImageMask); a plain grey
                // image there is read as a soft mask, as Pdfium and
                // Poppler do.
                dict.get(b"Mask").ok().and_then(|o| res.stream(o)).map(|m| {
                    let stencil = m
                        .dict
                        .get(b"ImageMask")
                        .ok()
                        .and_then(|o| res.resolve(o))
                        .and_then(|o| o.as_bool().ok())
                        .unwrap_or(false);
                    (m, !stencil)
                })
            });
        // JPEG 2000 alpha applies when /SMaskInData asks for it and no
        // /SMask overrides it.
        let smask_in_data = dict
            .get(b"SMaskInData")
            .ok()
            .and_then(|o| res.int(o))
            .is_some_and(|v| v != 0);
        let codec_alpha = s
            .alpha
            .take()
            .filter(|a| smask_in_data && a.len() >= w * h)
            .map(|a| (s.width, s.height, a));
        let alpha = match alpha_src {
            Some((mask_stream, soft)) => self.mask_alpha(mask_stream, soft),
            None => codec_alpha,
        };
        // A mask finer than the image: bring the colours up to the mask's
        // resolution so its edges stay sharp.
        let (mut rgba, w, h) = match &alpha {
            Some((mw, mh, _))
                if (*mw as usize > w || *mh as usize > h)
                    && (*mw as u64) * (*mh as u64) <= MAX_MASK_UPSCALE_PIXELS =>
            {
                match upscale_rgba(rgba, w, h, *mw as usize, *mh as usize) {
                    Ok(up) => (up, *mw as usize, *mh as usize),
                    Err(orig) => (orig, w, h),
                }
            }
            _ => (rgba, w, h),
        };
        if let Some(alpha) = alpha {
            let (mw, mh) = (alpha.0 as usize, alpha.1 as usize);
            // The mask column of each image column (nearest sample).
            let columns: Vec<usize> = (0..w).map(|x| (x * mw / w).min(mw - 1)).collect();
            for_each_row(&mut rgba, w * 4, 0, |_, y, out| {
                let my = (y * mh / h).min(mh - 1);
                let row = &alpha.2[my * mw..][..mw];
                for (px, &mx) in out.as_chunks_mut::<4>().0.iter_mut().zip(&columns) {
                    let [r, g, b, a] = *px;
                    let a = (a as u16 * row[mx] as u16 + 127) / 255;
                    // Premultiply. Every other pixel is opaque, or cleared
                    // by the colour key, so this is the only place.
                    if a != 255 {
                        let scale = |c: u8| ((c as u16 * a + 127) / 255) as u8;
                        *px = [scale(r), scale(g), scale(b), a as u8];
                    } else {
                        px[3] = 255;
                    }
                }
            });
        }
        Some(Pixmap::from_vec(
            rgba,
            IntSize::from_wh(w as u32, h as u32)?,
        ))
    }

    /// Alpha values (0–255) of a /SMask (`soft`) or stencil /Mask image.
    fn mask_alpha(&mut self, stream: &Stream, soft: bool) -> Option<(u32, u32, Vec<u8>)> {
        let res = self.res;
        let mut s = self.decode_samples(&stream.dict, &stream.content, "Do")?;
        if s.ncomp == 0 {
            s.ncomp = 1;
        }
        let max = s.max();
        let decode = stream
            .dict
            .get(b"Decode")
            .ok()
            .and_then(|o| num_array(&res, o))
            .filter(|v| v.len() >= 2)
            .map(|v| [v[0], v[1]]);
        let (w, h) = (s.width as usize, s.height as usize);
        let alpha = |sample: u32| {
            let raw = sample as f32 / max;
            let a = if soft {
                let d = decode.unwrap_or([0.0, 1.0]);
                d[0] + raw * (d[1] - d[0])
            } else {
                // Stencil: sample 1 masks out, unless /Decode [1 0].
                let inverted = decode.is_some_and(|d| d[0] > d[1]);
                let masked = (raw >= 0.5) != inverted;
                if masked { 0.0 } else { 1.0 }
            };
            (a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
        };
        let mut out = vec![0u8; w * h];
        if s.ncomp == 1 && s.bpc <= 8 && w > 0 {
            let table: Vec<u8> = (0..1u32 << s.bpc).map(alpha).collect();
            for_each_row(&mut out, w, w, |row, y, out| {
                s.unpack_row(y, row);
                for (a, &v) in out.iter_mut().zip(&*row) {
                    *a = table[v as usize];
                }
            });
        } else {
            for (i, a) in out.iter_mut().enumerate() {
                *a = alpha(s.get(i % w, i / w, 0));
            }
        }
        Some((s.width, s.height, out))
    }

    /// Draw `pixmap` over the image unit square under the CTM.
    fn draw_pixmap_unit(&mut self, pixmap: &Pixmap, interpolate: bool, opacity: f32) {
        let (w, h) = (pixmap.width() as f32, pixmap.height() as f32);
        // Image pixels → user space (row 0 at the top of the unit square).
        let to_user = Transform::from_row(1.0 / w, 0.0, 0.0, -1.0 / h, 0.0, 1.0);
        let mut to_device = self.gs.ctm.pre_concat(to_user);
        let mut sx = (to_device.sx * to_device.sx + to_device.ky * to_device.ky).sqrt();
        let mut sy = (to_device.kx * to_device.kx + to_device.sy * to_device.sy).sqrt();
        if !(sx.is_finite() && sy.is_finite()) || sx == 0.0 || sy == 0.0 {
            return;
        }
        // An image thinner than a device pixel (a rule drawn as a 1×1
        // image) is widened to one pixel about its centre, as Pdfium does.
        let (fx, fy) = ((1.0 / (sx * w)).max(1.0), (1.0 / (sy * h)).max(1.0));
        if fx > 1.0 || fy > 1.0 {
            to_device = to_device
                .pre_translate(w / 2.0, h / 2.0)
                .pre_scale(fx, fy)
                .pre_translate(-w / 2.0, -h / 2.0);
            sx *= fx;
            sy *= fy;
        }
        // Box-filter large reductions first: bilinear sampling alone
        // aliases badly when many source pixels fall on one device pixel.
        let kx = (1.0 / sx).floor().max(1.0) as u32;
        let ky = (1.0 / sy).floor().max(1.0) as u32;
        let reduced;
        let (src, ts) = if kx > 1 || ky > 1 {
            reduced = box_reduce(pixmap, kx, ky);
            let fx = pixmap.width() as f32 / reduced.width() as f32;
            let fy = pixmap.height() as f32 / reduced.height() as f32;
            (&reduced, to_device.pre_scale(fx, fy))
        } else {
            (pixmap, to_device)
        };
        let upscale = sx.min(sy) * kx.min(ky) as f32;
        let quality = if upscale > 2.0 && !interpolate {
            FilterQuality::Nearest
        } else {
            FilterQuality::Bilinear
        };
        let paint = PixmapPaint {
            opacity: opacity.clamp(0.0, 1.0),
            blend_mode: self.gs.blend,
            quality,
        };
        let mask = self.mask();
        let drawn = quality == FilterQuality::Bilinear
            && paint.blend_mode == tiny_skia::BlendMode::SourceOver
            && super::blit::draw_upright(
                &mut self.target.as_mut(),
                src.as_ref(),
                ts,
                paint.opacity,
                mask.as_deref(),
            );
        if !drawn {
            self.target
                .draw_pixmap(0, 0, src.as_ref(), &paint, ts, mask.as_deref());
        }
    }

    /// Paint the fill colour through a stencil (ImageMask) pixmap.
    fn draw_stencil(&mut self, stencil: &Pixmap, interpolate: bool) {
        match self.gs.fill.clone() {
            PaintSrc::Solid(None) => {}
            PaintSrc::Solid(Some([r, g, b])) => {
                let mut colored = stencil.clone();
                let (r, g, b) = ((r * 255.0) as u16, (g * 255.0) as u16, (b * 255.0) as u16);
                let row_len = colored.width() as usize * 4;
                for_each_row(colored.data_mut(), row_len, 0, |_, _, row| {
                    for px in row.as_chunks_mut::<4>().0 {
                        let a = px[3] as u16;
                        px[0] = ((r * a + 127) / 255) as u8;
                        px[1] = ((g * a + 127) / 255) as u8;
                        px[2] = ((b * a + 127) / 255) as u8;
                    }
                });
                self.draw_pixmap_unit(&colored, interpolate, self.gs.fill_alpha);
            }
            src @ PaintSrc::Shader(_) => {
                // Render the stencil into a device-space mask, then fill the
                // page with the pattern through it.
                let Some(mut layer) = Pixmap::new(self.target.width(), self.target.height()) else {
                    return;
                };
                let saved = std::mem::replace(&mut self.target, layer);
                self.draw_pixmap_unit(stencil, interpolate, 1.0);
                layer = std::mem::replace(&mut self.target, saved);
                // Only the stencil's device bounds can be painted.
                let (tw, th) = (self.target.width() as usize, self.target.height() as usize);
                let Some(b) =
                    Rect::from_ltrb(0.0, 0.0, 1.0, 1.0).and_then(|r| r.transform(self.gs.ctm))
                else {
                    return;
                };
                let x0 = (b.left().floor() - 1.0).clamp(0.0, tw as f32) as usize;
                let y0 = (b.top().floor() - 1.0).clamp(0.0, th as f32) as usize;
                let x1 = (b.right().ceil() + 1.0).clamp(0.0, tw as f32) as usize;
                let y1 = (b.bottom().ceil() + 1.0).clamp(0.0, th as f32) as usize;
                if x0 >= x1 || y0 >= y1 {
                    return;
                }
                let Some(mut mask) = Mask::new(tw as u32, th as u32) else {
                    return;
                };
                let clip = self.mask();
                let (md, ld) = (mask.data_mut(), layer.data());
                for y in y0..y1 {
                    for x in x0..x1 {
                        let i = y * tw + x;
                        let mut a = ld[i * 4 + 3];
                        if let Some(c) = &clip {
                            a = ((a as u16 * c.data()[i] as u16 + 127) / 255) as u8;
                        }
                        md[i] = a;
                    }
                }
                let Some(rect) = Rect::from_ltrb(x0 as f32, y0 as f32, x1 as f32, y1 as f32) else {
                    return;
                };
                if let Some(paint) = self.paint_for(&src, self.gs.fill_alpha, Transform::identity())
                {
                    self.target
                        .fill_rect(rect, &paint, Transform::identity(), Some(&mask));
                }
            }
        }
    }
}

/// Sample buffers from this many bytes on are converted on several threads.
const PARALLEL_CONVERT_BYTES: usize = 1 << 20;

/// Call `draw(scratch, y, row)` for each `row_len`-byte row of `out`, on
/// several threads for a large buffer. `scratch` is `scratch_len` bytes that
/// one thread reuses between rows.
fn for_each_row(
    out: &mut [u8],
    row_len: usize,
    scratch_len: usize,
    draw: impl Fn(&mut [u8], usize, &mut [u8]) + Sync + Send,
) {
    let row_len = row_len.max(1);
    if out.len() >= PARALLEL_CONVERT_BYTES && rayon::current_num_threads() > 1 {
        use rayon::prelude::*;
        out.par_chunks_exact_mut(row_len)
            .enumerate()
            .with_min_len(8)
            .for_each_init(
                || vec![0u8; scratch_len],
                |scratch, (y, row)| draw(scratch, y, row),
            );
    } else {
        let mut scratch = vec![0u8; scratch_len];
        for (y, row) in out.chunks_exact_mut(row_len).enumerate() {
            draw(&mut scratch, y, row);
        }
    }
}

/// Largest mask (in pixels) an image is upscaled to.
const MAX_MASK_UPSCALE_PIXELS: u64 = 16 << 20;

/// Bilinear resample of opaque RGBA rows (`w`×`h`) to `nw`×`nh`; the
/// input comes back unchanged when that is not possible.
fn upscale_rgba(
    rgba: Vec<u8>,
    w: usize,
    h: usize,
    nw: usize,
    nh: usize,
) -> Result<Vec<u8>, Vec<u8>> {
    let (Some(src_size), Some(mut dst)) = (
        IntSize::from_wh(w as u32, h as u32),
        Pixmap::new(nw as u32, nh as u32),
    ) else {
        return Err(rgba);
    };
    // Checked first: `Pixmap::from_vec` drops a buffer it rejects.
    if rgba.len() != w * h * 4 {
        return Err(rgba);
    }
    let Some(src) = Pixmap::from_vec(rgba, src_size) else {
        return Err(Vec::new());
    };
    let paint = PixmapPaint {
        opacity: 1.0,
        blend_mode: tiny_skia::BlendMode::Source,
        quality: FilterQuality::Bilinear,
    };
    let ts = Transform::from_scale(nw as f32 / w as f32, nh as f32 / h as f32);
    // Over the empty raster, source-over gives what `Source` would.
    if !super::blit::draw_upright(&mut dst.as_mut(), src.as_ref(), ts, 1.0, None) {
        dst.draw_pixmap(0, 0, src.as_ref(), &paint, ts, None);
    }
    Ok(dst.take())
}

/// An ImageMask as a white pixmap whose alpha marks painted pixels.
fn stencil_pixmap(s: &Samples, dict: &Dictionary, res: &Res) -> Option<Pixmap> {
    let inverted = dict
        .get(b"Decode")
        .ok()
        .and_then(|o| num_array(res, o))
        .is_some_and(|v| v.len() >= 2 && v[0] > v[1]);
    let (w, h) = (s.width as usize, s.height as usize);
    let max = s.max();
    let mut data = vec![0u8; w * h * 4];
    // Sample 0 paints, unless /Decode [1 0].
    let paints = |sample: u32| (sample as f32 >= max / 2.0) == inverted;
    if s.ncomp == 1 && s.bpc <= 8 && w > 0 {
        let table: Vec<[u8; 4]> = (0..1u32 << s.bpc)
            .map(|v| if paints(v) { [255; 4] } else { [0; 4] })
            .collect();
        for_each_row(&mut data, w * 4, w, |row, y, out| {
            s.unpack_row(y, row);
            for (px, &v) in out.as_chunks_mut::<4>().0.iter_mut().zip(&*row) {
                *px = table[v as usize];
            }
        });
    } else {
        for (i, px) in data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            if paints(s.get(i % w, i / w, 0)) {
                *px = [255; 4];
            }
        }
    }
    Pixmap::from_vec(data, IntSize::from_wh(s.width, s.height)?)
}

/// Add each pixel of `block` to `sum`.
#[inline(always)]
fn add_pixels(sum: &mut [u32; 4], block: &[u8]) {
    let mut s = *sum;
    for px in block.as_chunks::<4>().0 {
        for c in 0..4 {
            s[c] += u32::from(px[c]);
        }
    }
    *sum = s;
}

/// [`add_pixels`] for each `N`-byte block of `row`.
fn add_blocks<const N: usize>(acc: &mut [[u32; 4]], row: &[u8]) {
    let (blocks, rest) = row.as_chunks::<N>();
    for (sum, block) in acc.iter_mut().zip(blocks) {
        add_pixels(sum, block);
    }
    if let Some(sum) = acc.get_mut(blocks.len()) {
        add_pixels(sum, rest);
    }
}

/// Images from this many pixels on are box-reduced on several threads.
const PARALLEL_REDUCE_PIXELS: usize = 1 << 20;

/// Average `kx` × `ky` blocks (premultiplied RGBA).
fn box_reduce(src: &Pixmap, kx: u32, ky: u32) -> Pixmap {
    let (w, h) = (src.width() as usize, src.height() as usize);
    // Larger blocks would overflow the sums.
    let (kx, ky) = (kx.min(4096) as usize, ky.min(4096) as usize);
    let nw = w.div_ceil(kx).max(1);
    let nh = h.div_ceil(ky).max(1);
    let mut out = Pixmap::new(nw as u32, nh as u32).expect("non-empty");
    let data = src.data();
    // Output row `oy` averages the `ky` source rows from `oy * ky`; `acc` is
    // room for their sums.
    let reduce_row = |acc: &mut Vec<[u32; 4]>, (oy, out_row): (usize, &mut [u8])| {
        acc.fill([0; 4]);
        // Source rows are summed one at a time, in memory order.
        for row in data.chunks_exact(w * 4).skip(oy * ky).take(ky) {
            // A block width known at compile time sums much faster.
            match kx {
                2 => add_blocks::<8>(acc, row),
                3 => add_blocks::<12>(acc, row),
                4 => add_blocks::<16>(acc, row),
                _ => {
                    for (sum, block) in acc.iter_mut().zip(row.chunks(kx * 4)) {
                        add_pixels(sum, block);
                    }
                }
            }
        }
        let height = ky.min(h - oy * ky);
        for (ox, (px, sum)) in out_row
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(acc.iter())
            .enumerate()
        {
            let n = (kx.min(w - ox * kx) * height).max(1) as u32;
            for c in 0..4 {
                px[c] = ((sum[c] + n / 2) / n) as u8;
            }
        }
    };
    if w * h >= PARALLEL_REDUCE_PIXELS && rayon::current_num_threads() > 1 {
        use rayon::prelude::*;
        out.data_mut()
            .par_chunks_exact_mut(nw * 4)
            .enumerate()
            .for_each_init(|| vec![[0u32; 4]; nw], reduce_row);
    } else {
        let mut acc = vec![[0u32; 4]; nw];
        for row in out.data_mut().chunks_exact_mut(nw * 4).enumerate() {
            reduce_row(&mut acc, row);
        }
    }
    out
}
