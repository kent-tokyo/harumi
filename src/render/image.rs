//! Image XObjects and inline images (§8.9): decoding filters, colour
//! conversion, masks and drawing.

use std::sync::Arc;

use lopdf::{Dictionary, Object, ObjectId, Stream};
use tiny_skia::{Color, FilterQuality, IntSize, Mask, Paint, Pixmap, PixmapPaint, Rect, Transform};

use super::color::ColorSpace;
use super::interp::{Frame, PaintSrc, Renderer};
use super::obj::{MAX_STREAM_BYTES, Res, Resources, num_array};
use super::{DecodedImage, ImageFilter, ImageRequest};

/// Largest image (in samples) the renderer decodes.
const MAX_IMAGE_PIXELS: u64 = 1 << 28;

/// Raw image samples: `height` rows of `ncomp * bpc`-bit samples, each row
/// padded to a byte.
pub(crate) struct Samples {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) ncomp: usize,
    pub(crate) bpc: u32,
    pub(crate) data: Vec<u8>,
    /// Colour space implied by the codec (JPEG component count), used when
    /// the dictionary has none.
    pub(crate) codec_space: Option<ColorSpace>,
    /// One 8-bit alpha value per pixel carried by the codec itself
    /// (JPEG 2000 with `/SMaskInData`).
    pub(crate) alpha: Option<Vec<u8>>,
}

impl Samples {
    fn stride(&self) -> usize {
        (self.width as usize * self.ncomp * self.bpc as usize).div_ceil(8)
    }

    /// Sample `c` of pixel `(x, y)` as a raw integer.
    fn get(&self, x: usize, y: usize, c: usize) -> u32 {
        let bpc = self.bpc as usize;
        let row = y * self.stride();
        let idx = x * self.ncomp + c;
        match bpc {
            8 => *self.data.get(row + idx).unwrap_or(&0) as u32,
            16 => {
                let i = row + idx * 2;
                match self.data.get(i..i + 2) {
                    Some(b) => u16::from_be_bytes([b[0], b[1]]) as u32,
                    None => 0,
                }
            }
            _ => {
                let bit = idx * bpc;
                let byte = *self.data.get(row + bit / 8).unwrap_or(&0) as u32;
                let shift = 8 - bpc - (bit % 8);
                (byte >> shift) & ((1 << bpc) - 1)
            }
        }
    }

    fn max(&self) -> f32 {
        ((1u64 << self.bpc) - 1) as f32
    }

    /// The samples of component 0 along row `y` of a single-component image
    /// of at most 8 bits, one byte each; the same values as [`Self::get`].
    fn unpack_row(&self, y: usize, out: &mut [u8]) {
        let bpc = self.bpc as usize;
        let row = self.data.get(y * self.stride()..).unwrap_or(&[]);
        match bpc {
            8 => {
                let n = out.len().min(row.len());
                out[..n].copy_from_slice(&row[..n]);
                out[n..].fill(0);
            }
            1 | 2 | 4 => {
                let mask = (1u8 << bpc) - 1;
                for (i, chunk) in out.chunks_mut(8 / bpc).enumerate() {
                    let byte = row.get(i).copied().unwrap_or(0);
                    for (k, v) in chunk.iter_mut().enumerate() {
                        *v = (byte >> (8 - bpc * (k + 1))) & mask;
                    }
                }
            }
            _ => {
                for (x, v) in out.iter_mut().enumerate() {
                    *v = self.get(x, y, 0) as u8;
                }
            }
        }
    }
}

/// Image dictionary keys, with inline-image abbreviations expanded.
fn expand_key(key: &[u8]) -> &[u8] {
    match key {
        b"W" => b"Width",
        b"H" => b"Height",
        b"BPC" => b"BitsPerComponent",
        b"CS" => b"ColorSpace",
        b"D" => b"Decode",
        b"DP" => b"DecodeParms",
        b"F" => b"Filter",
        b"IM" => b"ImageMask",
        b"I" => b"Interpolate",
        b"L" => b"Length",
        other => other,
    }
}

fn expand_value(obj: &Object) -> Object {
    match obj {
        Object::Name(n) => Object::Name(
            match n.as_slice() {
                b"G" => b"DeviceGray".as_slice(),
                b"RGB" => b"DeviceRGB",
                b"CMYK" => b"DeviceCMYK",
                b"I" => b"Indexed",
                b"AHx" => b"ASCIIHexDecode",
                b"A85" => b"ASCII85Decode",
                b"LZW" => b"LZWDecode",
                b"Fl" => b"FlateDecode",
                b"RL" => b"RunLengthDecode",
                b"CCF" => b"CCITTFaxDecode",
                b"DCT" => b"DCTDecode",
                other => other,
            }
            .to_vec(),
        ),
        Object::Array(a) => Object::Array(a.iter().map(expand_value).collect()),
        other => other.clone(),
    }
}

fn expand_inline(dict: &Dictionary) -> Dictionary {
    let mut out = Dictionary::new();
    for (k, v) in dict.iter() {
        let key = expand_key(k);
        // Keep the ColorSpace operand of an Indexed array untouched except
        // for its family name.
        out.set(key.to_vec(), expand_value(v));
    }
    out
}

fn filters_of(res: &Res, dict: &Dictionary) -> Vec<(Vec<u8>, Option<Dictionary>)> {
    let names: Vec<Vec<u8>> = match dict.get(b"Filter").ok().and_then(|o| res.resolve(o)) {
        Some(Object::Name(n)) => vec![n.clone()],
        Some(Object::Array(a)) => a
            .iter()
            .filter_map(|o| res.name(o).map(<[u8]>::to_vec))
            .collect(),
        _ => Vec::new(),
    };
    let params: Vec<Option<Dictionary>> =
        match dict.get(b"DecodeParms").ok().and_then(|o| res.resolve(o)) {
            Some(Object::Dictionary(d)) => vec![Some(d.clone())],
            Some(Object::Array(a)) => a.iter().map(|o| res.dict(o).cloned()).collect(),
            _ => Vec::new(),
        };
    names
        .into_iter()
        .enumerate()
        .map(|(i, n)| (n, params.get(i).cloned().flatten()))
        .collect()
}

fn is_image_filter(name: &[u8]) -> bool {
    matches!(
        name,
        b"DCTDecode" | b"JPXDecode" | b"JBIG2Decode" | b"CCITTFaxDecode"
    )
}

/// Decode a JPEG, letting the decoder reduce it by `shrink` (1, 2, 4 or 8)
/// in the DCT domain when the image is drawn that much smaller.
/// Built-in JPEG 2000 decode (`jpx` feature) to 8-bit samples, plus the
/// codestream's own alpha channel when `/SMaskInData` asks for it.
///
/// With a `/ColorSpace` in the image dictionary and no `/SMaskInData`,
/// every codestream channel is a colour component of that space (DeviceN
/// images may have any count); otherwise the codestream's colour space
/// decides and a trailing alpha channel is split off.
#[cfg(feature = "jpx")]
fn decode_jpx(
    data: &[u8],
    has_color_space: bool,
    smask_in_data: bool,
    indexed: bool,
) -> Option<(DecodedImage, Option<Vec<u8>>)> {
    use hayro_jpeg2000::{ColorSpace as Jcs, DecodeSettings, DecoderContext, Image};
    let settings = DecodeSettings {
        // With an /Indexed colour space the PDF palette applies to the raw
        // indices (a codestream palette is ignored, as Pdfium does).
        resolve_palette_indices: !indexed,
        strict: false,
        target_resolution: None,
    };
    let image = Image::new(data, &settings).ok()?;
    let (width, height) = (image.width(), image.height());
    if u64::from(width) * u64::from(height) * 4 > MAX_STREAM_BYTES as u64 {
        return None;
    }
    let mut ncomp: u8 = match image.color_space() {
        Jcs::Gray => 1,
        Jcs::RGB => 3,
        Jcs::CMYK => 4,
        Jcs::Unknown { num_channels } | Jcs::Icc { num_channels, .. } => *num_channels,
    };
    let mut has_alpha = image.has_alpha();
    let total = ncomp as usize + usize::from(has_alpha);
    if has_color_space && !smask_in_data {
        ncomp = u8::try_from(total).ok()?;
        has_alpha = false;
    }
    if ncomp == 0 {
        return None;
    }
    let mut ctx = DecoderContext::default();
    let mut bitmap = image.decode(&mut ctx).ok()?.data_u8();
    // Samples are scaled to 8 bits; palette indices must keep their value.
    let depth = image.original_bit_depth();
    if indexed && (1..8).contains(&depth) {
        let max = f32::from((1u16 << depth) as u8 - 1);
        for v in &mut bitmap {
            *v = (f32::from(*v) * max / 255.0).round() as u8;
        }
    }
    let px = width as usize * height as usize;
    if bitmap.len() < px * total {
        return None;
    }
    let (data, alpha) = if has_alpha {
        let pixels = bitmap.chunks_exact(total).take(px);
        let color = pixels
            .clone()
            .flat_map(|p| p[..ncomp as usize].iter().copied())
            .collect();
        let alpha = pixels.map(|p| p[total - 1]).collect();
        (color, smask_in_data.then_some(alpha))
    } else {
        (bitmap[..px * total].to_vec(), None)
    };
    Some((DecodedImage::new(width, height, ncomp, data), alpha))
}

/// Built-in JBIG2 decode (`jbig2` feature): 8-bit grey, 0 is black.
#[cfg(feature = "jbig2")]
fn decode_jbig2(data: &[u8], globals: Option<&[u8]>) -> Option<DecodedImage> {
    let settings = hayro_jbig2::DecodeSettings { strict: false };
    let globals = globals
        .map(|g| hayro_jbig2::Globals::new(g, &settings))
        .transpose()
        .ok()?;
    let page = hayro_jbig2::Page::new_embedded(data, globals.as_ref(), &settings).ok()?;
    let (width, height) = (page.width(), page.height());
    let px = width as usize * height as usize;
    if px > MAX_STREAM_BYTES {
        return None;
    }

    struct Luma8 {
        out: Vec<u8>,
        pos: usize,
    }
    impl hayro_jbig2::Decoder for Luma8 {
        fn push_pixel(&mut self, black: bool) {
            if black && let Some(p) = self.out.get_mut(self.pos) {
                *p = 0;
            }
            self.pos += 1;
        }
        fn push_pixel_chunk(&mut self, black: bool, chunk_count: u32) {
            let n = chunk_count as usize * 8;
            if black {
                let end = (self.pos + n).min(self.out.len());
                if self.pos < end {
                    self.out[self.pos..end].fill(0);
                }
            }
            self.pos += n;
        }
        fn next_line(&mut self) {}
    }

    let mut dec = Luma8 {
        out: vec![0xFF; px],
        pos: 0,
    };
    page.decode(&mut dec).ok()?;
    Some(DecodedImage::new(width, height, 1, dec.out))
}

fn decode_jpeg(data_in: &[u8], shrink: u32) -> Option<DecodedImage> {
    decode_jpeg_once(data_in, shrink).or_else(|| {
        // A truncated stream (no EOI marker) fails outright; with the marker
        // added the decoder returns what is there, as Pdfium and Poppler draw.
        let mut data = data_in.to_vec();
        data.extend_from_slice(&[0xFF, 0xD9]);
        decode_jpeg_once(&data, shrink)
    })
}

fn decode_jpeg_once(data_in: &[u8], shrink: u32) -> Option<DecodedImage> {
    let mut dec = jpeg_decoder::Decoder::new(data_in);
    dec.set_max_decoding_buffer_size(MAX_STREAM_BYTES);
    if shrink > 1 {
        dec.read_info().ok()?;
        let info = dec.info()?;
        let w = (info.width as u32).div_ceil(shrink) as u16;
        let h = (info.height as u32).div_ceil(shrink) as u16;
        dec.scale(w, h).ok()?;
    }
    let pixels = dec.decode().ok()?;
    let info = dec.info()?;
    let (components, mut data) = match info.pixel_format {
        jpeg_decoder::PixelFormat::L8 => (1, pixels),
        jpeg_decoder::PixelFormat::L16 => (1, pixels.chunks(2).map(|p| p[0]).collect()),
        jpeg_decoder::PixelFormat::RGB24 => (3, pixels),
        jpeg_decoder::PixelFormat::CMYK32 => (4, pixels),
    };
    if components == 4 {
        // jpeg-decoder inverts CMYK (assuming Adobe-style storage); PDF
        // wants the stored values, with any inversion left to /Decode.
        for v in &mut data {
            *v = 255 - *v;
        }
    }
    Some(DecodedImage::new(
        info.width as u32,
        info.height as u32,
        components,
        data,
    ))
}

fn decode_ccitt(
    data: &[u8],
    params: Option<&Dictionary>,
    width: u32,
    height: u32,
) -> Option<Vec<u8>> {
    let p = |key: &[u8]| params.and_then(|d| d.get(key).ok());
    let k = p(b"K").and_then(|o| o.as_i64().ok()).unwrap_or(0);
    let columns = p(b"Columns")
        .and_then(|o| o.as_i64().ok())
        .map(|c| c as u32)
        .unwrap_or(width.max(1));
    let black_is_1 = matches!(p(b"BlackIs1"), Some(Object::Boolean(true)));
    let stride = (columns as usize).div_ceil(8);
    let mut out = Vec::with_capacity(stride * height as usize);
    let mut push_line = |transitions: &[u32]| {
        let mut row = vec![0u8; stride];
        for (x, color) in fax::decoder::pels(transitions, columns).enumerate() {
            // PDF samples: 0 = black unless BlackIs1.
            let black = color == fax::Color::Black;
            let bit = if black == black_is_1 { 1 } else { 0 };
            if bit == 1 {
                row[x / 8] |= 0x80 >> (x % 8);
            }
        }
        out.extend_from_slice(&row);
    };
    let ok = if k < 0 {
        fax::decoder::decode_g4(data.iter().copied(), columns, Some(height), &mut push_line)
    } else {
        fax::decoder::decode_g3(data.iter().copied(), &mut push_line)
    };
    if ok.is_none() && out.is_empty() {
        return None;
    }
    // Pad missing rows with white.
    let white = if black_is_1 { 0 } else { 0xFF };
    out.resize(stride * height as usize, white);
    Some(out)
}

impl<'a> Renderer<'a> {
    /// Decode an image stream to samples (after all filters).
    pub(crate) fn decode_samples(
        &mut self,
        dict: &Dictionary,
        content: &[u8],
        op: &str,
    ) -> Option<Samples> {
        let res = self.res;
        let width = dict.get(b"Width").ok().and_then(|o| res.int(o))?;
        let height = dict.get(b"Height").ok().and_then(|o| res.int(o))?;
        if width <= 0
            || height <= 0
            || (width as u64).saturating_mul(height as u64) > MAX_IMAGE_PIXELS
        {
            self.warn(Some(op), "image size invalid or too large");
            return None;
        }
        let (width, height) = (width as u32, height as u32);
        let image_mask = matches!(
            dict.get(b"ImageMask").ok().and_then(|o| res.resolve(o)),
            Some(Object::Boolean(true))
        );
        let mut bpc = dict
            .get(b"BitsPerComponent")
            .ok()
            .and_then(|o| res.int(o))
            .unwrap_or(if image_mask { 1 } else { 8 }) as u32;
        if !matches!(bpc, 1 | 2 | 4 | 8 | 16) {
            bpc = 8;
        }

        let filters = filters_of(&res, dict);
        let split = filters
            .iter()
            .position(|(n, _)| is_image_filter(n))
            .unwrap_or(filters.len());
        // Generic filters before the image codec go through lopdf.
        let mut data = if split == 0 {
            content.to_vec()
        } else {
            let mut d = Dictionary::new();
            d.set(
                "Filter",
                Object::Array(
                    filters[..split]
                        .iter()
                        .map(|(n, _)| Object::Name(n.clone()))
                        .collect(),
                ),
            );
            d.set(
                "DecodeParms",
                Object::Array(
                    filters[..split]
                        .iter()
                        .map(|(_, p)| p.clone().map(Object::Dictionary).unwrap_or(Object::Null))
                        .collect(),
                ),
            );
            let s = Stream::new(d, content.to_vec());
            match super::obj::decompress(&s) {
                Some(v) => v,
                None => {
                    self.warn(Some(op), "image data could not be decompressed");
                    return None;
                }
            }
        };

        let mut ncomp = None;
        if let Some((name, params)) = filters.get(split) {
            let filter = match name.as_slice() {
                b"DCTDecode" => Some(ImageFilter::Dct),
                b"JPXDecode" => Some(ImageFilter::Jpx),
                b"JBIG2Decode" => Some(ImageFilter::Jbig2),
                _ => None,
            };
            if let Some(filter) = filter {
                let globals = params
                    .as_ref()
                    .and_then(|p| p.get(b"JBIG2Globals").ok())
                    .and_then(|o| res.stream(o))
                    .and_then(|s| res.stream_data(s));
                let request = ImageRequest {
                    filter,
                    data: &data,
                    jbig2_globals: globals.as_deref(),
                    width,
                    height,
                };
                #[allow(unused_mut)]
                let mut codec_alpha = None;
                let decoded = self
                    .image_decoder
                    .and_then(|d| d.decode(&request))
                    .or_else(|| match filter {
                        ImageFilter::Dct => decode_jpeg(&data, self.jpeg_shrink),
                        #[cfg(feature = "jpx")]
                        ImageFilter::Jpx => decode_jpx(
                            &data,
                            dict.has(b"ColorSpace"),
                            dict.get(b"SMaskInData")
                                .ok()
                                .and_then(|o| res.int(o))
                                .is_some_and(|v| v != 0),
                            dict.get(b"ColorSpace")
                                .ok()
                                .and_then(|o| res.resolve(o))
                                .and_then(|o| o.as_array().ok())
                                .and_then(|a| a.first())
                                .and_then(|o| res.name(o))
                                .is_some_and(|n| n == b"Indexed" || n == b"I"),
                        )
                        .map(|(img, alpha)| {
                            codec_alpha = alpha;
                            img
                        }),
                        #[cfg(feature = "jbig2")]
                        ImageFilter::Jbig2 => decode_jbig2(&data, globals.as_deref()),
                        #[allow(unreachable_patterns)]
                        _ => None,
                    });
                let Some(img) = decoded else {
                    let what = match filter {
                        ImageFilter::Dct => "JPEG (DCTDecode) image could not be decoded",
                        ImageFilter::Jpx if cfg!(feature = "jpx") => {
                            "JPEG 2000 (JPXDecode) image could not be decoded; drawn as grey"
                        }
                        ImageFilter::Jpx => {
                            "JPEG 2000 (JPXDecode) images need the `jpx` feature or an \
                             ImageDecoder; drawn as grey"
                        }
                        ImageFilter::Jbig2 if cfg!(feature = "jbig2") => {
                            "JBIG2 image could not be decoded; drawn as grey"
                        }
                        ImageFilter::Jbig2 => {
                            "JBIG2 images need the `jbig2` feature or an ImageDecoder; \
                             drawn as grey"
                        }
                    };
                    self.warn(Some(op), what);
                    if filter != ImageFilter::Dct {
                        self.placeholder = true;
                    }
                    return None;
                };
                let codec_space = Some(ColorSpace::device_for(img.components as usize));
                let (w, h) = (img.width, img.height);
                let samples = Samples {
                    width: w,
                    height: h,
                    ncomp: img.components as usize,
                    bpc: 8,
                    data: img.data,
                    codec_space: codec_space.clone(),
                    alpha: codec_alpha,
                };
                if image_mask {
                    // Threshold 8-bit masks to bits.
                    return Some(Samples {
                        ncomp: 1,
                        ..samples
                    });
                }
                return Some(samples);
            } else if name.as_slice() == b"CCITTFaxDecode" {
                match decode_ccitt(&data, params.as_ref(), width, height) {
                    Some(d) => {
                        data = d;
                        bpc = 1;
                        ncomp = Some(1);
                    }
                    None => {
                        self.warn(Some(op), "CCITT fax image could not be decoded");
                        return None;
                    }
                }
            }
        }
        Some(Samples {
            width,
            height,
            ncomp: ncomp.unwrap_or(0),
            bpc,
            data,
            codec_space: None,
            alpha: None,
        })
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
            let mut row = vec![0u8; w];
            for (y, out) in rgba.chunks_exact_mut(w * 4).enumerate() {
                s.unpack_row(y, &mut row);
                for (px, &v) in out.as_chunks_mut::<4>().0.iter_mut().zip(&row) {
                    *px = table[v as usize];
                }
            }
        } else if fast && plain_rgb {
            for (y, out) in rgba.chunks_exact_mut(w * 4).enumerate() {
                let row = s.data[y * stride..][..w * 3].as_chunks::<3>().0;
                for (px, c) in out.as_chunks_mut::<4>().0.iter_mut().zip(row) {
                    *px = [c[0], c[1], c[2], 255];
                }
            }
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
            for (y, out) in rgba.chunks_exact_mut(w.max(1) * 4).enumerate() {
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
            }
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
            let mut row = vec![0u8; w];
            for (y, out) in out.chunks_exact_mut(w).enumerate() {
                s.unpack_row(y, &mut row);
                for (a, &v) in out.iter_mut().zip(&row) {
                    *a = table[v as usize];
                }
            }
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
                for px in colored.data_mut().as_chunks_mut::<4>().0 {
                    let a = px[3] as u16;
                    px[0] = ((r * a + 127) / 255) as u8;
                    px[1] = ((g * a + 127) / 255) as u8;
                    px[2] = ((b * a + 127) / 255) as u8;
                }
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
    let Some(src) = Pixmap::from_vec(rgba.clone(), src_size) else {
        return Err(rgba);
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
        let mut row = vec![0u8; w];
        for (y, out) in data.chunks_exact_mut(w * 4).enumerate() {
            s.unpack_row(y, &mut row);
            for (px, &v) in out.as_chunks_mut::<4>().0.iter_mut().zip(&row) {
                *px = table[v as usize];
            }
        }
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
    let (kx, ky) = (kx as usize, ky as usize);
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
