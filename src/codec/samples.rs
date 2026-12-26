//! Image streams (§8.9) to raw samples: every filter an image can use.

use lopdf::{Dictionary, Object, Stream};

use super::color::ColorSpace;
use super::obj::{MAX_STREAM_BYTES, Res};

/// Decoded 8-bit samples returned by an `ImageDecoder`.
///
/// `data` holds `width * height * components` bytes, row-major, with the
/// sample meaning a PDF filter would produce: 1 component is grey (for
/// JBIG2, 0 is black), 3 are RGB, 4 are CMYK (not inverted).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedImage {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Components per pixel: 1, 3 or 4.
    pub components: u8,
    /// Samples.
    pub data: Vec<u8>,
}

impl DecodedImage {
    /// Wrap decoded samples.
    pub fn new(width: u32, height: u32, components: u8, data: Vec<u8>) -> Self {
        Self {
            width,
            height,
            components,
            data,
        }
    }
}

/// Largest image (in samples) that is decoded.
const MAX_IMAGE_PIXELS: u64 = 1 << 28;

/// Whether a codec's own size is implausibly larger than the image
/// dictionary says, which would decode far more than was asked for.
fn oversized(width: u32, height: u32, declared: (u32, u32)) -> bool {
    let declared = u64::from(declared.0) * u64::from(declared.1);
    u64::from(width) * u64::from(height) > declared.saturating_mul(4).max(1 << 22)
}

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
    pub(crate) fn stride(&self) -> usize {
        (self.width as usize * self.ncomp * self.bpc as usize).div_ceil(8)
    }

    /// Sample `c` of pixel `(x, y)` as a raw integer.
    pub(crate) fn get(&self, x: usize, y: usize, c: usize) -> u32 {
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

    pub(crate) fn max(&self) -> f32 {
        ((1u64 << self.bpc) - 1) as f32
    }

    /// The samples of component 0 along row `y` of a single-component image
    /// of at most 8 bits, one byte each; the same values as [`Self::get`].
    pub(crate) fn unpack_row(&self, y: usize, out: &mut [u8]) {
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

pub(crate) fn expand_inline(dict: &Dictionary) -> Dictionary {
    let mut out = Dictionary::new();
    for (k, v) in dict.iter() {
        let key = expand_key(k);
        // Keep the ColorSpace operand of an Indexed array untouched except
        // for its family name.
        out.set(key.to_vec(), expand_value(v));
    }
    out
}

pub(crate) fn filters_of(res: &Res, dict: &Dictionary) -> Vec<(Vec<u8>, Option<Dictionary>)> {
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
    declared: (u32, u32),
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
    if oversized(width, height, declared)
        || u64::from(width) * u64::from(height) * 4 > MAX_STREAM_BYTES as u64
    {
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
    let decode_whole = || {
        let mut ctx = DecoderContext::default();
        Some(image.decode(&mut ctx).ok()?.data_u8())
    };
    let mut bitmap =
        decode_jpx_tiles(data, &settings, width, height, total).or_else(decode_whole)?;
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

/// The interleaved 8-bit samples of a tiled image, its tiles decoded on
/// several threads. `None` leaves the image to be decoded as a whole.
#[cfg(feature = "jpx")]
fn decode_jpx_tiles(
    data: &[u8],
    settings: &hayro_jpeg2000::DecodeSettings,
    width: u32,
    height: u32,
    channels: usize,
) -> Option<Vec<u8>> {
    use hayro_jpeg2000::{DecoderContext, Image};
    use rayon::prelude::*;
    if rayon::current_num_threads() < 2 {
        return None;
    }
    let tiles = super::jpx_tiles::split(data)?;
    let decoded: Vec<Vec<u8>> = tiles
        .par_iter()
        .map(|tile| {
            let image = Image::new(&tile.data, settings).ok()?;
            if (image.width() as usize, image.height() as usize) != (tile.width, tile.height) {
                return None;
            }
            let mut ctx = DecoderContext::default();
            let samples = image.decode(&mut ctx).ok()?.data_u8();
            (samples.len() == tile.width * tile.height * channels).then_some(samples)
        })
        .collect::<Option<_>>()?;
    let width = width as usize;
    let mut out = vec![0u8; width * height as usize * channels];
    for (tile, samples) in tiles.iter().zip(decoded) {
        let row = tile.width * channels;
        for (y, source) in samples.chunks_exact(row).enumerate() {
            let at = ((tile.y + y) * width + tile.x) * channels;
            out.get_mut(at..at + row)?.copy_from_slice(source);
        }
    }
    Some(out)
}

/// Built-in JBIG2 decode (`jbig2` feature): 8-bit grey, 0 is black.
#[cfg(feature = "jbig2")]
fn decode_jbig2(data: &[u8], globals: Option<&[u8]>, declared: (u32, u32)) -> Option<DecodedImage> {
    let settings = hayro_jbig2::DecodeSettings { strict: false };
    let globals = globals
        .map(|g| hayro_jbig2::Globals::new(g, &settings))
        .transpose()
        .ok()?;
    let page = hayro_jbig2::Page::new_embedded(data, globals.as_ref(), &settings).ok()?;
    let (width, height) = (page.width(), page.height());
    let px = width as usize * height as usize;
    if oversized(width, height, declared) || px > MAX_STREAM_BYTES {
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

fn decode_jpeg(data_in: &[u8], shrink: u32, declared: (u32, u32)) -> Option<DecodedImage> {
    let mut header = jpeg_decoder::Decoder::new(data_in);
    if header.read_info().is_ok()
        && header
            .info()
            .is_some_and(|i| oversized(i.width.into(), i.height.into(), declared))
    {
        return None;
    }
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
    let columns = match p(b"Columns").and_then(|o| o.as_i64().ok()) {
        Some(c) => u32::try_from(c).ok()?,
        None => width.max(1),
    };
    // A hostile `/Columns` must not decide how much is allocated.
    if columns == 0 || u64::from(columns) * u64::from(height) > MAX_IMAGE_PIXELS {
        return None;
    }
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
        // Group 3 data has no row count of its own.
        if out.len() < stride * height as usize {
            out.extend_from_slice(&row);
        }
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

/// One image for an outside decoder, before the built-in ones are tried.
#[cfg_attr(not(feature = "render"), allow(dead_code))]
pub(crate) struct Request<'a> {
    /// `DCTDecode`, `JPXDecode` or `JBIG2Decode`.
    pub(crate) filter: &'a [u8],
    pub(crate) data: &'a [u8],
    pub(crate) jbig2_globals: Option<&'a [u8]>,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// Why an image could not be decoded.
#[cfg_attr(not(feature = "render"), allow(dead_code))]
pub(crate) struct Failure {
    pub(crate) message: &'static str,
    /// The renderer draws a grey box instead.
    pub(crate) placeholder: bool,
}

fn fail<T>(message: &'static str) -> Result<T, Failure> {
    Err(Failure {
        message,
        placeholder: false,
    })
}

/// Decode an image stream to samples (after all filters).
pub(crate) fn decode(
    res: &Res,
    dict: &Dictionary,
    content: &[u8],
    jpeg_shrink: u32,
    external: &mut dyn FnMut(&Request) -> Option<DecodedImage>,
) -> Result<Samples, Failure> {
    let width = dict.get(b"Width").ok().and_then(|o| res.int(o));
    let height = dict.get(b"Height").ok().and_then(|o| res.int(o));
    let (Some(width), Some(height)) = (width, height) else {
        return fail("image has no size");
    };
    if width <= 0 || height <= 0 || (width as u64).saturating_mul(height as u64) > MAX_IMAGE_PIXELS
    {
        return fail("image size invalid or too large");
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

    let filters = filters_of(res, dict);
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
                return fail("image data could not be decompressed");
            }
        }
    };

    let mut ncomp = None;
    if let Some((name, params)) = filters.get(split) {
        if matches!(
            name.as_slice(),
            b"DCTDecode" | b"JPXDecode" | b"JBIG2Decode"
        ) {
            let filter = name.as_slice();
            let globals = params
                .as_ref()
                .and_then(|p| p.get(b"JBIG2Globals").ok())
                .and_then(|o| res.stream(o))
                .and_then(|s| res.stream_data(s));
            let request = Request {
                filter,
                data: &data,
                jbig2_globals: globals.as_deref(),
                width,
                height,
            };
            #[allow(unused_mut)]
            let mut codec_alpha = None;
            let decoded = external(&request).or_else(|| match filter {
                b"DCTDecode" => decode_jpeg(&data, jpeg_shrink, (width, height)),
                #[cfg(feature = "jpx")]
                b"JPXDecode" => decode_jpx(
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
                    (width, height),
                )
                .map(|(img, alpha)| {
                    codec_alpha = alpha;
                    img
                }),
                #[cfg(feature = "jbig2")]
                b"JBIG2Decode" => decode_jbig2(&data, globals.as_deref(), (width, height)),
                #[allow(unreachable_patterns)]
                _ => None,
            });
            let Some(img) = decoded else {
                let what = match filter {
                    b"DCTDecode" => "JPEG (DCTDecode) image could not be decoded",
                    b"JPXDecode" if cfg!(feature = "jpx") => {
                        "JPEG 2000 (JPXDecode) image could not be decoded; drawn as grey"
                    }
                    b"JPXDecode" => {
                        "JPEG 2000 (JPXDecode) images need the `jpx` feature or an \
                             ImageDecoder; drawn as grey"
                    }
                    b"JBIG2Decode" if cfg!(feature = "jbig2") => {
                        "JBIG2 image could not be decoded; drawn as grey"
                    }
                    _ => {
                        "JBIG2 images need the `jbig2` feature or an ImageDecoder; \
                             drawn as grey"
                    }
                };
                return Err(Failure {
                    message: what,
                    placeholder: filter != b"DCTDecode",
                });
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
                return Ok(Samples {
                    ncomp: 1,
                    ..samples
                });
            }
            return Ok(samples);
        } else if name.as_slice() == b"CCITTFaxDecode" {
            match decode_ccitt(&data, params.as_ref(), width, height) {
                Some(d) => {
                    data = d;
                    bpc = 1;
                    ncomp = Some(1);
                }
                None => {
                    return fail("CCITT fax image could not be decoded");
                }
            }
        }
    }
    Ok(Samples {
        width,
        height,
        ncomp: ncomp.unwrap_or(0),
        bpc,
        data,
        codec_space: None,
        alpha: None,
    })
}
