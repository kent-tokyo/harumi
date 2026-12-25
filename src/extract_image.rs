use std::collections::HashSet;

use crate::codec::content::Operation;
use lopdf::{Dictionary, Object, ObjectId, Stream};

use crate::codec::color::ColorSpace;
use crate::codec::obj::{self, Res, Resources, num_array};
use crate::codec::samples::{self, Samples, expand_inline, filters_of};
use crate::error::{Error, Result};

/// Format of the bytes stored in [`PageImage::bytes`].
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageImageFormat {
    /// Complete JPEG file bytes (DCTDecode stream).
    Jpeg,
    /// Complete PNG file bytes (all other raster formats).
    Png,
}

/// A raster image extracted from a PDF page.
///
/// Returned by [`Document::extract_page_image`](crate::Document::extract_page_image)
/// and [`Document::extract_page_images`](crate::Document::extract_page_images).
///
/// These are the images the page draws, including inline images and images
/// inside Form XObjects. The page itself is not rasterized (see the `render`
/// feature for that), and soft masks are not applied.
///
/// `JBIG2Decode` images need the `jbig2` feature and `JPXDecode` images the
/// `jpx` feature.
#[non_exhaustive]
#[derive(Debug, Clone)]
pub struct PageImage {
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Raw image file bytes. JPEG bytes when `format == Jpeg`; PNG bytes when `format == Png`.
    pub bytes: Vec<u8>,
    /// Encoding of `bytes`.
    pub format: PageImageFormat,
    /// Where the page first draws the image: `[x, y, width, height]` of its
    /// bounding box in PDF points.
    pub bbox: Option<[f32; 4]>,
}

/// Largest image (in pixels) converted.
const MAX_PIXELS: u64 = 1 << 26;
/// Most images collected from one page.
const MAX_IMAGES: usize = 4096;
/// Most pixels converted for one page.
const MAX_PAGE_PIXELS: u64 = 1 << 28;
/// Most content bytes parsed for one page, forms included.
const MAX_CONTENT_BYTES: usize = 512 * 1024 * 1024;
const MAX_FORM_DEPTH: usize = 16;
/// Entries in the sample → colour cache.
const MAX_CACHE: usize = 1 << 16;

type Matrix = [f32; 6];

fn concat(m: Matrix, n: Matrix) -> Matrix {
    [
        m[0] * n[0] + m[1] * n[2],
        m[0] * n[1] + m[1] * n[3],
        m[2] * n[0] + m[3] * n[2],
        m[2] * n[1] + m[3] * n[3],
        m[4] * n[0] + m[5] * n[2] + n[4],
        m[4] * n[1] + m[5] * n[3] + n[5],
    ]
}

/// The bounding box of the unit square an image fills.
fn bounds(m: Matrix) -> Option<[f32; 4]> {
    let xs = [m[4], m[4] + m[0], m[4] + m[2], m[4] + m[0] + m[2]];
    let ys = [m[5], m[5] + m[1], m[5] + m[3], m[5] + m[1] + m[3]];
    let low = |v: [f32; 4]| v.into_iter().fold(f32::INFINITY, f32::min);
    let high = |v: [f32; 4]| v.into_iter().fold(f32::NEG_INFINITY, f32::max);
    let b = [low(xs), low(ys), high(xs) - low(xs), high(ys) - low(ys)];
    b.iter().all(|v| v.is_finite()).then_some(b)
}

fn matrix(objects: &[Object]) -> Option<Matrix> {
    let v: Vec<f32> = objects.iter().filter_map(obj::op_num).collect();
    v.try_into().ok()
}

enum Source<'a> {
    XObject(&'a Stream),
    Inline(Stream),
}

/// An image a page draws, not yet decoded.
struct Placed<'a> {
    source: Source<'a>,
    /// Where its colour space names are looked up.
    resources: Resources<'a>,
    bbox: Option<[f32; 4]>,
}

impl Placed<'_> {
    fn stream(&self) -> &Stream {
        match &self.source {
            Source::XObject(s) => s,
            Source::Inline(s) => s,
        }
    }

    fn pixels(&self, res: &Res) -> u64 {
        let side = |key: &[u8]| {
            let v = self.stream().dict.get(key).ok().and_then(|o| res.int(o));
            v.and_then(|v| u64::try_from(v).ok()).unwrap_or(0)
        };
        side(b"Width").saturating_mul(side(b"Height"))
    }
}

struct Walk<'a> {
    res: Res<'a>,
    images: Vec<Placed<'a>>,
    seen: HashSet<ObjectId>,
    forms: Vec<ObjectId>,
    invocations: usize,
    bytes: usize,
}

impl<'a> Walk<'a> {
    fn run(&mut self, data: &[u8], resources: Resources<'a>, mut ctm: Matrix) {
        self.bytes = self.bytes.saturating_add(data.len());
        if self.bytes > MAX_CONTENT_BYTES {
            return;
        }
        let mut saved = Vec::new();
        let (operations, _) = crate::codec::content::parse(data);
        for op in operations.iter() {
            if self.images.len() >= MAX_IMAGES {
                return;
            }
            match op.operator {
                "q" if saved.len() < 512 => saved.push(ctm),
                "Q" => ctm = saved.pop().unwrap_or(ctm),
                "cm" => {
                    if let Some(m) = matrix(op.operands) {
                        ctm = concat(m, ctm);
                    }
                }
                "Do" => self.invoke(&op, resources, ctm),
                "BI" => {
                    if let Some(Object::Stream(s)) = op.operands.first() {
                        let inline = Stream::new(expand_inline(&s.dict), s.content.clone());
                        self.images.push(Placed {
                            source: Source::Inline(inline),
                            resources,
                            bbox: bounds(ctm),
                        });
                    }
                }
                _ => {}
            }
        }
    }

    fn invoke(&mut self, op: &Operation, resources: Resources<'a>, ctm: Matrix) {
        let Some(Ok(name)) = op.operands.first().map(Object::as_name) else {
            return;
        };
        let Some(&Object::Reference(id)) = resources.lookup(&self.res, b"XObject", name) else {
            return;
        };
        let Ok(stream) = self.res.doc.get_object(id).and_then(Object::as_stream) else {
            return;
        };
        match stream.dict.get(b"Subtype").and_then(Object::as_name) {
            Ok(b"Image") => {
                if self.seen.insert(id) {
                    self.images.push(Placed {
                        source: Source::XObject(stream),
                        resources,
                        bbox: bounds(ctm),
                    });
                }
            }
            Ok(b"Form") => {
                self.invocations += 1;
                if self.invocations > crate::limits::MAX_FORM_INVOCATIONS
                    || self.forms.len() >= MAX_FORM_DEPTH
                    || self.forms.contains(&id)
                {
                    return;
                }
                let res = self.res;
                let Some(data) = res.stream_data(stream) else {
                    return;
                };
                let own = stream.dict.get(b"Resources").ok();
                let inner = Resources {
                    dict: own.and_then(|o| res.dict(o)).or(resources.dict),
                    parent: resources.dict,
                };
                let form = stream
                    .dict
                    .get(b"Matrix")
                    .ok()
                    .and_then(|o| num_array(&res, o))
                    .and_then(|v| Matrix::try_from(v).ok());
                self.forms.push(id);
                self.run(&data, inner, form.map_or(ctm, |m| concat(m, ctm)));
                self.forms.pop();
            }
            _ => {}
        }
    }
}

/// The page's resources and those of the nearest ancestor that has others.
fn page_resources<'a>(res: &Res<'a>, page_id: ObjectId) -> Resources<'a> {
    let mut found = Vec::new();
    let mut id = Some(page_id);
    for _ in 0..32 {
        let Some(dict) = id.and_then(|id| res.doc.get_object(id).ok()?.as_dict().ok()) else {
            break;
        };
        if let Some(r) = dict.get(b"Resources").ok().and_then(|o| res.dict(o)) {
            found.push(r);
        }
        id = dict.get(b"Parent").and_then(Object::as_reference).ok();
    }
    Resources {
        dict: found.first().copied(),
        parent: found.get(1).copied(),
    }
}

/// The images a page draws, in painting order; each XObject once.
fn placed_images(doc: &lopdf::Document, page_id: ObjectId) -> Vec<Placed<'_>> {
    let res = Res::new(doc);
    let mut walk = Walk {
        res,
        images: Vec::new(),
        seen: HashSet::new(),
        forms: Vec::new(),
        invocations: 0,
        bytes: 0,
    };
    let data = crate::extract::page_content_streams(doc, page_id).join(&b'\n');
    let identity = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    walk.run(&data, page_resources(&res, page_id), identity);
    walk.images
}

fn png_bytes(width: u32, height: u32, gray: bool, pixels: &[u8]) -> Result<Vec<u8>> {
    let error = |e: png::EncodingError| Error::ImageDecode(e.to_string());
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(if gray {
        png::ColorType::Grayscale
    } else {
        png::ColorType::Rgb
    });
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(error)?;
    writer.write_image_data(pixels).map_err(error)?;
    writer.finish().map_err(error)?;
    Ok(out)
}

/// `[min, max]` per component for turning raw samples into colour values.
fn decode_ranges(res: &Res, dict: &Dictionary, space: &ColorSpace, s: &Samples) -> Vec<[f32; 2]> {
    let given = dict.get(b"Decode").ok().and_then(|o| num_array(res, o));
    (0..space.n_comps())
        .map(|c| {
            if let Some(&[low, high]) = given.as_deref().and_then(|d| d.get(2 * c..2 * c + 2)) {
                return [low, high];
            }
            match space {
                ColorSpace::Indexed { .. } => [0.0, s.max()],
                ColorSpace::Lab { range, .. } => match c {
                    0 => [0.0, 100.0],
                    1 => [range[0], range[1]],
                    _ => [range[2], range[3]],
                },
                _ => [0.0, 1.0],
            }
        })
        .collect()
}

/// Converted colours by sample. Each key has one slot, so a lookup costs the
/// same whatever the image holds.
struct ColorCache {
    slots: Vec<Option<(u64, [u8; 3])>>,
    /// Whether every key is its own slot index.
    direct: bool,
}

impl ColorCache {
    /// For keys of `bits` bits, of an image of `pixels` pixels.
    fn new(bits: u32, pixels: usize) -> Self {
        let wanted = pixels.clamp(2, MAX_CACHE).next_power_of_two();
        let direct = bits <= wanted.ilog2();
        let len = if direct { 1 << bits } else { wanted };
        Self {
            slots: vec![None; len],
            direct,
        }
    }

    fn get_or_insert(&mut self, key: u64, color: impl FnOnce() -> [u8; 3]) -> [u8; 3] {
        let slot = if self.direct {
            key as usize
        } else {
            // Fibonacci hashing: the top bits of the product are well mixed.
            let mixed = key.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            (mixed >> (64 - self.slots.len().ilog2())) as usize
        };
        match self.slots[slot] {
            Some((cached, rgb)) if cached == key => rgb,
            _ => {
                let rgb = color();
                self.slots[slot] = Some((key, rgb));
                rgb
            }
        }
    }
}

/// Samples as 8-bit grey or RGB pixels (`true` for grey).
fn convert(
    res: &Res,
    dict: &Dictionary,
    space: &ColorSpace,
    mut samples: Samples,
) -> Result<(bool, Vec<u8>)> {
    let (w, h) = (samples.width as usize, samples.height as usize);
    // Samples may carry more components than the space (a JPEG 2000 alpha
    // channel); only the colour ones are read.
    let n = space.n_comps();
    let ranges = decode_ranges(res, dict, space, &samples);
    let gray = matches!(space, ColorSpace::Gray);
    let identity = ranges.iter().all(|r| *r == [0.0, 1.0]) && samples.ncomp == n;
    if samples.bpc == 8 && identity && matches!(space, ColorSpace::Gray | ColorSpace::Rgb) {
        // The samples are the pixels; a short stream is padded.
        samples.data.resize(w * h * n, 0);
        return Ok((gray, samples.data));
    }
    let channels = if gray { 1 } else { 3 };
    let max = samples.max();
    let color = |raw: &[u32]| -> [u8; 3] {
        let values: Vec<f32> = raw
            .iter()
            .zip(&ranges)
            .map(|(&v, r)| r[0] + v as f32 * (r[1] - r[0]) / max)
            .collect();
        let rgb = space.to_rgb(&values).unwrap_or([1.0; 3]);
        rgb.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
    };
    // Images repeat few colours, so each distinct sample is converted once.
    let bits = n as u32 * samples.bpc;
    let mut cache = ColorCache::new(bits, w * h);
    let mut out = Vec::with_capacity(w * h * channels);
    let mut raw = vec![0; n];
    for y in 0..h {
        for x in 0..w {
            let mut key = 0u64;
            for (c, v) in raw.iter_mut().enumerate() {
                *v = samples.get(x, y, c);
                key = key.wrapping_shl(samples.bpc) | u64::from(*v);
            }
            // A key only stands for one sample when it holds all its bits.
            let rgb = if bits <= 64 {
                cache.get_or_insert(key, || color(&raw))
            } else {
                color(&raw)
            };
            out.extend_from_slice(&rgb[..channels]);
        }
    }
    Ok((gray, out))
}

/// Decodes one placed image into a JPEG or PNG file.
fn page_image(res: &Res, placed: &Placed) -> Result<PageImage> {
    let stream = placed.stream();
    let dict = &stream.dict;
    let invalid = |m: &str| Error::InvalidInput(format!("image: {m}"));
    let pixels = placed.pixels(res);
    if pixels == 0 || pixels > MAX_PIXELS {
        return Err(invalid("size is missing, zero or too large"));
    }
    let mask = matches!(
        dict.get(b"ImageMask").ok().and_then(|o| res.resolve(o)),
        Some(Object::Boolean(true))
    );
    let space = dict
        .get(b"ColorSpace")
        .ok()
        .and_then(|o| ColorSpace::parse(res, &placed.resources, o));

    // A grey or RGB JPEG is already a file.
    let filters = filters_of(res, dict);
    if !mask
        && matches!(filters.as_slice(), [(name, _)] if name == b"DCTDecode")
        && !dict.has(b"Decode")
        && matches!(
            space,
            None | Some(ColorSpace::Gray | ColorSpace::Rgb | ColorSpace::CalRgb { .. })
        )
        && let Ok((width, height)) = crate::draw::image::parse_jpeg_dims(&stream.content)
        && u64::from(width) * u64::from(height) <= MAX_PIXELS
    {
        return Ok(PageImage {
            width,
            height,
            bytes: stream.content.clone(),
            format: PageImageFormat::Jpeg,
            bbox: placed.bbox,
        });
    }

    let mut samples = samples::decode(res, dict, &stream.content, 1, &mut |_| None)
        .map_err(|f| invalid(f.message.split(';').next().unwrap_or(f.message)))?;
    let (width, height) = (samples.width, samples.height);
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(invalid("too large"));
    }
    let (gray, data) = if mask {
        let inverted = dict
            .get(b"Decode")
            .ok()
            .and_then(|o| num_array(res, o))
            .is_some_and(|v| v.len() >= 2 && v[0] > v[1]);
        samples.ncomp = 1;
        let max = samples.max();
        let mut out = Vec::with_capacity(width as usize * height as usize);
        for y in 0..height as usize {
            for x in 0..width as usize {
                // Painted pixels are black.
                let paints = (samples.get(x, y, 0) as f32 >= max / 2.0) == inverted;
                out.push(if paints { 0 } else { 255 });
            }
        }
        (true, out)
    } else {
        // A codec with fewer components than the entry asks for wins over it.
        let space = match (space, samples.codec_space.clone()) {
            (Some(s), Some(codec)) if s.n_comps() > samples.ncomp => codec,
            (Some(s), _) => s,
            (None, Some(codec)) => codec,
            (None, None) => ColorSpace::Gray,
        };
        if samples.ncomp == 0 {
            samples.ncomp = space.n_comps();
        }
        if !(1..=32).contains(&samples.ncomp)
            || space.n_comps() > samples.ncomp
            || matches!(space, ColorSpace::Pattern { .. })
        {
            return Err(invalid("unsupported colour space"));
        }
        if samples.alpha.is_none() && samples.data.len() < samples.stride() {
            return Err(invalid("no pixel data"));
        }
        convert(res, dict, &space, samples)?
    };
    Ok(PageImage {
        width,
        height,
        bytes: png_bytes(width, height, gray, &data)?,
        format: PageImageFormat::Png,
        bbox: placed.bbox,
    })
}

/// Extracts the largest image the page draws that can be decoded.
pub(crate) fn extract_largest_image_on_page(
    doc: &lopdf::Document,
    page_id: ObjectId,
) -> Result<PageImage> {
    let res = Res::new(doc);
    let mut images = placed_images(doc, page_id);
    images.sort_by_key(|i| std::cmp::Reverse(i.pixels(&res)));
    let mut failure = None;
    for image in images.iter().take(8) {
        match page_image(&res, image) {
            Ok(image) => return Ok(image),
            Err(e) => failure = failure.or(Some(e)),
        }
    }
    Err(failure.unwrap_or_else(|| {
        Error::InvalidInput("page draws no Image XObject or inline image".into())
    }))
}

/// Extracts every image the page draws.
///
/// Images that cannot be decoded are skipped; it is an error when none is left.
pub(crate) fn extract_all_images_on_page(
    doc: &lopdf::Document,
    page_id: ObjectId,
) -> Result<Vec<PageImage>> {
    let res = Res::new(doc);
    let mut budget = MAX_PAGE_PIXELS;
    let placed = placed_images(doc, page_id);
    // The images that fit the page's pixel budget, in painting order.
    let fitting: Vec<&Placed> = placed
        .iter()
        .take_while(|image| {
            let left = budget.checked_sub(image.pixels(&res).min(MAX_PIXELS));
            budget = left.unwrap_or(budget);
            left.is_some()
        })
        .collect();
    // Images are decoded independently, so several can be at once.
    let decoded: Vec<Result<PageImage>> = if fitting.len() > 1 && rayon::current_num_threads() > 1 {
        use rayon::prelude::*;
        fitting
            .par_iter()
            .map(|image| page_image(&res, image))
            .collect()
    } else {
        fitting
            .iter()
            .map(|image| page_image(&res, image))
            .collect()
    };
    let mut out = Vec::new();
    let mut failure = None;
    for image in decoded {
        match image {
            Ok(image) => out.push(image),
            Err(e) => failure = failure.or(Some(e)),
        }
    }
    if out.is_empty() {
        return Err(failure.unwrap_or_else(|| {
            Error::InvalidInput("page draws no Image XObject or inline image".into())
        }));
    }
    Ok(out)
}
