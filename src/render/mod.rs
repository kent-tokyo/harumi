//! Page rasterisation (`render` feature).
//!
//! [`Document::render_page`] interprets a page's content stream and paints
//! it into an RGBA8 buffer with [tiny-skia](https://docs.rs/tiny-skia), in
//! pure Rust and without C dependencies, so it also works on WASM.

mod annot;
pub(crate) mod annot_ap;
mod blit;
mod builtin_enc;
mod cache;
mod cmap;
mod color;
mod content;
mod fallback;
mod font;
mod function;
mod image;
mod interp;
mod mesh;
pub(crate) mod obj;
mod shading;
#[cfg(feature = "standard-fonts")]
mod std_fonts;
mod std_glyph_map;
mod text;

use tiny_skia::{Color, IntSize, Pixmap, Transform};

use crate::Document;
use crate::error::{Error, Result};

pub use annot::AnnotationMode;
pub use cache::RenderCache;
use interp::{Frame, Renderer};
use obj::{Res, Resources};

/// Largest raster side accepted by [`Document::render_page`], in pixels.
pub const MAX_RENDER_SIDE: u32 = 16_384;
/// Largest raster area accepted by [`Document::render_page`], in pixels.
pub const MAX_RENDER_PIXELS: u64 = 1 << 28;

/// A rectangle of the rendered page, in output pixels (origin top-left).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RenderRegion {
    /// Left edge, in pixels from the left of the full page raster.
    pub x: u32,
    /// Top edge, in pixels from the top of the full page raster.
    pub y: u32,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

impl RenderRegion {
    /// A region of `width` × `height` pixels at `(x, y)`.
    pub fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

/// Options for [`Document::render_page`].
///
/// The default renders at 72 dpi (one pixel per PDF point) on a white
/// background with anti-aliasing.
///
/// ```
/// use harumi::RenderOptions;
///
/// let opts = RenderOptions::new().with_scale(2.0).with_anti_alias(true);
/// assert_eq!(opts.scale(), 2.0);
/// ```
#[derive(Clone)]
pub struct RenderOptions {
    scale: f32,
    fit: Option<(u32, u32)>,
    background: Option<[u8; 4]>,
    region: Option<RenderRegion>,
    anti_alias: bool,
    fonts: FontFallbacks,
    image_decoder: Option<std::sync::Arc<dyn ImageDecoder>>,
    cache: Option<std::sync::Arc<RenderCache>>,
    annotations: AnnotationMode,
}

impl std::fmt::Debug for RenderOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RenderOptions")
            .field("scale", &self.scale)
            .field("fit", &self.fit)
            .field("background", &self.background)
            .field("region", &self.region)
            .field("anti_alias", &self.anti_alias)
            .field("fonts", &self.fonts)
            .field("image_decoder", &self.image_decoder.is_some())
            .field("cache", &self.cache)
            .field("annotations", &self.annotations)
            .finish()
    }
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            scale: 1.0,
            fit: None,
            background: Some([255, 255, 255, 255]),
            region: None,
            anti_alias: true,
            fonts: FontFallbacks::default(),
            image_decoder: None,
            cache: None,
            annotations: AnnotationMode::View,
        }
    }
}

impl RenderOptions {
    /// Default options (72 dpi, white background, anti-aliased).
    pub fn new() -> Self {
        Self::default()
    }

    /// Pixels per PDF point (`1.0` = 72 dpi, `2.0` = 144 dpi). Ignored when
    /// [`with_fit`](Self::with_fit) is set.
    pub fn with_scale(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }

    /// Scale the page to fit inside `width` × `height` pixels, keeping the
    /// aspect ratio. Overrides [`with_scale`](Self::with_scale).
    pub fn with_fit(mut self, width: u32, height: u32) -> Self {
        self.fit = Some((width, height));
        self
    }

    /// Background colour as straight (non-premultiplied) RGBA. `None`
    /// leaves the background transparent.
    pub fn with_background(mut self, rgba: Option<[u8; 4]>) -> Self {
        self.background = rgba;
        self
    }

    /// Render only this region of the full page raster (a tile).
    pub fn with_region(mut self, region: RenderRegion) -> Self {
        self.region = Some(region);
        self
    }

    /// Enable or disable anti-aliasing.
    pub fn with_anti_alias(mut self, on: bool) -> Self {
        self.anti_alias = on;
        self
    }

    /// Fonts used in place of fonts the PDF does not embed. Without them,
    /// text in non-embedded fonts is skipped (with a warning), except that
    /// with the `standard-fonts` feature Latin fonts fall back to built-in
    /// standard 14 substitutes.
    pub fn with_fallback_fonts(mut self, fonts: FontFallbacks) -> Self {
        self.fonts = fonts;
        self
    }

    /// Decode JPEG, JPEG 2000 and JBIG2 images with `decoder` (for example
    /// the browser's codecs on WASM). It is asked first; when it returns
    /// `None`, the built-in decoders are used: JPEG always, JPEG 2000 with
    /// the `jpx` feature and JBIG2 with the `jbig2` feature. Images no
    /// decoder handles are drawn as grey boxes.
    pub fn with_image_decoder(mut self, decoder: std::sync::Arc<dyn ImageDecoder>) -> Self {
        self.image_decoder = Some(decoder);
        self
    }

    /// Share parsed pages, fonts and decoded images between renders of one
    /// document (see [`RenderCache`]). Without a cache, each render starts
    /// from scratch.
    ///
    /// ```
    /// use std::sync::Arc;
    /// use harumi::{RenderCache, RenderOptions};
    ///
    /// let cache = Arc::new(RenderCache::new());
    /// let thumbnails = RenderOptions::new().with_fit(200, 200).with_cache(cache.clone());
    /// let full = RenderOptions::new().with_scale(2.0).with_cache(cache);
    /// # let _ = (thumbnails, full);
    /// ```
    pub fn with_cache(mut self, cache: std::sync::Arc<RenderCache>) -> Self {
        self.cache = Some(cache);
        self
    }

    /// Which annotations to draw over the page content (their `/AP /N`
    /// appearance streams). The default, [`AnnotationMode::View`], draws
    /// what a viewer shows on screen; [`AnnotationMode::None`] renders the
    /// page content only.
    ///
    /// ```
    /// use harumi::{AnnotationMode, RenderOptions};
    ///
    /// let opts = RenderOptions::new().with_annotations(AnnotationMode::None);
    /// assert_eq!(opts.annotations(), AnnotationMode::None);
    /// ```
    pub fn with_annotations(mut self, mode: AnnotationMode) -> Self {
        self.annotations = mode;
        self
    }

    /// Which annotations are drawn.
    pub fn annotations(&self) -> AnnotationMode {
        self.annotations
    }

    /// The configured cache, if any.
    pub fn cache(&self) -> Option<&std::sync::Arc<RenderCache>> {
        self.cache.as_ref()
    }

    /// The configured fallback fonts.
    pub fn fallback_fonts(&self) -> &FontFallbacks {
        &self.fonts
    }

    /// The configured scale (pixels per point).
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// The configured fit box, if any.
    pub fn fit(&self) -> Option<(u32, u32)> {
        self.fit
    }

    /// The configured background colour.
    pub fn background(&self) -> Option<[u8; 4]> {
        self.background
    }

    /// The configured region, if any.
    pub fn region(&self) -> Option<RenderRegion> {
        self.region
    }

    /// Whether anti-aliasing is on.
    pub fn anti_alias(&self) -> bool {
        self.anti_alias
    }
}

/// A family of fallback font, used for fonts a PDF does not embed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FallbackFamily {
    /// Serif Latin text (Times-Roman and similar).
    Serif,
    /// Sans-serif Latin text (Helvetica, Arial and similar).
    SansSerif,
    /// Monospaced Latin text (Courier and similar).
    Monospace,
    /// Japanese serif (Mincho), and the serif for any CJK script whose own
    /// family below is not set.
    Mincho,
    /// Japanese sans-serif (Gothic), and the sans-serif for any CJK script
    /// whose own family below is not set.
    Gothic,
    /// Simplified Chinese serif (Song, e.g. SimSun). Falls back to
    /// [`Mincho`](Self::Mincho) when not set.
    SongSC,
    /// Simplified Chinese sans-serif (Hei, e.g. SimHei). Falls back to
    /// [`Gothic`](Self::Gothic) when not set.
    HeiSC,
    /// Traditional Chinese serif (Ming, e.g. MingLiU). Falls back to
    /// [`Mincho`](Self::Mincho) when not set.
    MingTC,
    /// Traditional Chinese sans-serif (Hei, e.g. Microsoft JhengHei). Falls
    /// back to [`Gothic`](Self::Gothic) when not set.
    HeiTC,
    /// Korean serif (Batang, Myeongjo). Falls back to
    /// [`Mincho`](Self::Mincho) when not set.
    BatangKR,
    /// Korean sans-serif (Gulim, Dotum, Gothic). Falls back to
    /// [`Gothic`](Self::Gothic) when not set.
    GothicKR,
}

impl FallbackFamily {
    pub(crate) const COUNT: usize = 11;

    pub(crate) const ALL: [FallbackFamily; Self::COUNT] = [
        FallbackFamily::SansSerif,
        FallbackFamily::Serif,
        FallbackFamily::Monospace,
        FallbackFamily::Gothic,
        FallbackFamily::Mincho,
        FallbackFamily::HeiSC,
        FallbackFamily::SongSC,
        FallbackFamily::HeiTC,
        FallbackFamily::MingTC,
        FallbackFamily::GothicKR,
        FallbackFamily::BatangKR,
    ];

    fn slot(self) -> usize {
        match self {
            FallbackFamily::Serif => 0,
            FallbackFamily::SansSerif => 1,
            FallbackFamily::Monospace => 2,
            FallbackFamily::Mincho => 3,
            FallbackFamily::Gothic => 4,
            FallbackFamily::SongSC => 5,
            FallbackFamily::HeiSC => 6,
            FallbackFamily::MingTC => 7,
            FallbackFamily::HeiTC => 8,
            FallbackFamily::BatangKR => 9,
            FallbackFamily::GothicKR => 10,
        }
    }

    /// The family used in place of this one when it has no font: the
    /// script-specific CJK families map to [`Mincho`](Self::Mincho) (serif)
    /// or [`Gothic`](Self::Gothic) (sans-serif); the rest map to themselves.
    ///
    /// Callers that only supply Mincho / Gothic can map the families that
    /// [`Document::fallback_families`](crate::Document::fallback_families)
    /// reports through this.
    pub fn generic(self) -> FallbackFamily {
        match self {
            FallbackFamily::SongSC | FallbackFamily::MingTC | FallbackFamily::BatangKR => {
                FallbackFamily::Mincho
            }
            FallbackFamily::HeiSC | FallbackFamily::HeiTC | FallbackFamily::GothicKR => {
                FallbackFamily::Gothic
            }
            other => other,
        }
    }
}

/// TrueType / OpenType fonts that stand in for fonts a PDF does not embed
/// (the standard 14 fonts, or Japanese fonts referenced by name only).
///
/// On WASM, pass the font bytes in (for example fetched from a CDN). On
/// native targets [`FontFallbacks::from_system`] looks for common system
/// fonts.
///
/// ```
/// use harumi::{FallbackFamily, FontFallbacks, RenderOptions};
///
/// let noto = include_bytes!("../../tests/fixtures/NotoSansJP-Regular.ttf");
/// let fonts = FontFallbacks::new().with(FallbackFamily::Gothic, noto.to_vec());
/// let opts = RenderOptions::new().with_fallback_fonts(fonts);
/// # let _ = opts;
/// ```
#[derive(Clone, Default)]
pub struct FontFallbacks {
    fonts: [Option<(std::sync::Arc<[u8]>, u32)>; FallbackFamily::COUNT],
}

impl std::fmt::Debug for FontFallbacks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut list = f.debug_map();
        for family in FallbackFamily::ALL {
            if let Some((data, index)) = &self.fonts[family.slot()] {
                list.entry(
                    &family,
                    &format_args!("{} bytes, index {index}", data.len()),
                );
            }
        }
        list.finish()
    }
}

impl FontFallbacks {
    /// No fallback fonts.
    pub fn new() -> Self {
        Self::default()
    }

    /// Use `data` (a TrueType / OpenType font) for `family`.
    pub fn with(self, family: FallbackFamily, data: impl Into<std::sync::Arc<[u8]>>) -> Self {
        self.with_index(family, data, 0)
    }

    /// Use face `index` of the collection `data` (TTC / OTC) for `family`.
    pub fn with_index(
        mut self,
        family: FallbackFamily,
        data: impl Into<std::sync::Arc<[u8]>>,
        index: u32,
    ) -> Self {
        self.fonts[family.slot()] = Some((data.into(), index));
        self
    }

    /// Whether a font is set for `family`.
    pub fn has(&self, family: FallbackFamily) -> bool {
        self.fonts[family.slot()].is_some()
    }

    pub(crate) fn get(&self, family: FallbackFamily) -> Option<(std::sync::Arc<[u8]>, u32)> {
        self.fonts[family.slot()].clone()
    }

    /// Look for common system fonts (Windows, macOS, Linux) for each family.
    /// Families with no font found stay empty.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn from_system() -> Self {
        // `(path, face index)`; the Noto CJK collections hold JP, KR, SC, TC
        // and HK faces in that order.
        let candidates: [(FallbackFamily, &[(&str, u32)]); FallbackFamily::COUNT] = [
            (
                FallbackFamily::Serif,
                &[
                    ("C:\\Windows\\Fonts\\times.ttf", 0),
                    ("/System/Library/Fonts/Supplemental/Times New Roman.ttf", 0),
                    ("/Library/Fonts/Times New Roman.ttf", 0),
                    (
                        "/usr/share/fonts/truetype/liberation/LiberationSerif-Regular.ttf",
                        0,
                    ),
                    ("/usr/share/fonts/liberation/LiberationSerif-Regular.ttf", 0),
                    ("/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf", 0),
                ],
            ),
            (
                FallbackFamily::SansSerif,
                &[
                    ("C:\\Windows\\Fonts\\arial.ttf", 0),
                    ("/System/Library/Fonts/Supplemental/Arial.ttf", 0),
                    ("/Library/Fonts/Arial.ttf", 0),
                    (
                        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
                        0,
                    ),
                    ("/usr/share/fonts/liberation/LiberationSans-Regular.ttf", 0),
                    ("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", 0),
                ],
            ),
            (
                FallbackFamily::Monospace,
                &[
                    ("C:\\Windows\\Fonts\\cour.ttf", 0),
                    ("/System/Library/Fonts/Supplemental/Courier New.ttf", 0),
                    ("/Library/Fonts/Courier New.ttf", 0),
                    (
                        "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
                        0,
                    ),
                    ("/usr/share/fonts/liberation/LiberationMono-Regular.ttf", 0),
                    ("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf", 0),
                ],
            ),
            (
                FallbackFamily::Mincho,
                &[
                    ("C:\\Windows\\Fonts\\yumin.ttf", 0),
                    ("C:\\Windows\\Fonts\\msmincho.ttc", 0),
                    ("/System/Library/Fonts/ヒラギノ明朝 ProN.ttc", 0),
                    ("/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc", 0),
                    ("/usr/share/fonts/noto-cjk/NotoSerifCJK-Regular.ttc", 0),
                    ("/usr/share/fonts/opentype/ipafont-mincho/ipam.ttf", 0),
                ],
            ),
            (
                FallbackFamily::Gothic,
                &[
                    ("C:\\Windows\\Fonts\\YuGothR.ttc", 0),
                    ("C:\\Windows\\Fonts\\msgothic.ttc", 0),
                    ("/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc", 0),
                    ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 0),
                    ("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", 0),
                    ("/usr/share/fonts/opentype/ipafont-gothic/ipag.ttf", 0),
                ],
            ),
            (
                FallbackFamily::SongSC,
                &[
                    ("C:\\Windows\\Fonts\\simsun.ttc", 0),
                    ("/System/Library/Fonts/Supplemental/Songti.ttc", 0),
                    ("/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc", 2),
                    ("/usr/share/fonts/noto-cjk/NotoSerifCJK-Regular.ttc", 2),
                ],
            ),
            (
                FallbackFamily::HeiSC,
                &[
                    ("C:\\Windows\\Fonts\\msyh.ttc", 0),
                    ("C:\\Windows\\Fonts\\simhei.ttf", 0),
                    ("/System/Library/Fonts/PingFang.ttc", 0),
                    ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 2),
                    ("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", 2),
                ],
            ),
            (
                FallbackFamily::MingTC,
                &[
                    ("C:\\Windows\\Fonts\\mingliu.ttc", 0),
                    ("/System/Library/Fonts/Supplemental/Songti.ttc", 0),
                    ("/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc", 3),
                    ("/usr/share/fonts/noto-cjk/NotoSerifCJK-Regular.ttc", 3),
                ],
            ),
            (
                FallbackFamily::HeiTC,
                &[
                    ("C:\\Windows\\Fonts\\msjh.ttc", 0),
                    ("/System/Library/Fonts/PingFang.ttc", 0),
                    ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 3),
                    ("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", 3),
                ],
            ),
            (
                FallbackFamily::BatangKR,
                &[
                    ("C:\\Windows\\Fonts\\batang.ttc", 0),
                    ("/System/Library/Fonts/Supplemental/AppleMyungjo.ttf", 0),
                    ("/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc", 1),
                    ("/usr/share/fonts/noto-cjk/NotoSerifCJK-Regular.ttc", 1),
                ],
            ),
            (
                FallbackFamily::GothicKR,
                &[
                    ("C:\\Windows\\Fonts\\malgun.ttf", 0),
                    ("C:\\Windows\\Fonts\\gulim.ttc", 0),
                    ("/System/Library/Fonts/AppleSDGothicNeo.ttc", 0),
                    ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 1),
                    ("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", 1),
                ],
            ),
        ];
        let mut out = Self::new();
        // One collection file serves several families; read it once.
        let mut loaded: std::collections::HashMap<&str, std::sync::Arc<[u8]>> =
            std::collections::HashMap::new();
        for (family, paths) in candidates {
            let found = paths.iter().find_map(|&(path, index)| {
                if let Some(data) = loaded.get(path) {
                    return Some((data.clone(), index));
                }
                let data: std::sync::Arc<[u8]> = std::fs::read(path).ok()?.into();
                loaded.insert(path, data.clone());
                Some((data, index))
            });
            if let Some((data, index)) = found {
                out = out.with_index(family, data, index);
            }
        }
        out
    }
}

/// An image codec a PDF filter names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ImageFilter {
    /// `DCTDecode` (baseline / progressive JPEG).
    Dct,
    /// `JPXDecode` (JPEG 2000).
    Jpx,
    /// `JBIG2Decode`.
    Jbig2,
}

/// One image an [`ImageDecoder`] is asked to decode.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct ImageRequest<'a> {
    /// The codec.
    pub filter: ImageFilter,
    /// Encoded bytes (after any filters that precede the codec).
    pub data: &'a [u8],
    /// `JBIG2Globals` stream data, for JBIG2.
    pub jbig2_globals: Option<&'a [u8]>,
    /// `/Width` from the image dictionary.
    pub width: u32,
    /// `/Height` from the image dictionary.
    pub height: u32,
}

/// Decoded 8-bit samples returned by an [`ImageDecoder`].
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

/// A pluggable image codec for [`RenderOptions::with_image_decoder`].
pub trait ImageDecoder: Send + Sync {
    /// Decode `request`, or return `None` to use harumi's own handling.
    fn decode(&self, request: &ImageRequest<'_>) -> Option<DecodedImage>;
}

/// Something the renderer could not reproduce exactly. Rendering continues.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct RenderWarning {
    /// The content-stream operator involved, when there is one.
    pub operator: Option<String>,
    /// What was skipped or approximated.
    pub message: String,
}

/// A rendered page: straight (non-premultiplied) RGBA8 pixels, row-major,
/// top row first.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct RenderedPage {
    /// Width of `data` in pixels.
    pub width: u32,
    /// Height of `data` in pixels.
    pub height: u32,
    /// Bytes per row (`width * 4`).
    pub stride: usize,
    /// RGBA8 pixels.
    pub data: Vec<u8>,
    /// Width of the full page raster at this scale (differs from `width`
    /// when a region was rendered).
    pub page_width: u32,
    /// Height of the full page raster at this scale.
    pub page_height: u32,
    /// The scale that was used, in pixels per PDF point.
    pub scale: f32,
    /// Features that were skipped or approximated.
    pub warnings: Vec<RenderWarning>,
}

struct Layout {
    base: Transform,
    width: u32,
    height: u32,
    scale: f32,
}

fn page_layout(
    doc: &lopdf::Document,
    page_id: lopdf::ObjectId,
    opts: &RenderOptions,
) -> Result<Layout> {
    let geo = crate::extract::page_geometry(doc, page_id);
    let [a, b, c, d] = geo.crop_box;
    let (x0, x1) = (a.min(c), a.max(c));
    let (y0, y1) = (b.min(d), b.max(d));
    let uu = geo.user_unit;
    let w_pt = (x1 - x0) * uu;
    let h_pt = (y1 - y0) * uu;
    if !(w_pt > 0.0 && h_pt > 0.0) {
        return Err(Error::InvalidInput("page has an empty CropBox".into()));
    }
    let rotate = geo.rotate.rem_euclid(360) / 90 * 90;
    let (disp_w, disp_h) = if rotate % 180 == 0 {
        (w_pt, h_pt)
    } else {
        (h_pt, w_pt)
    };
    let scale = match opts.fit {
        Some((fw, fh)) => (fw as f32 / disp_w).min(fh as f32 / disp_h),
        None => opts.scale,
    };
    if !(scale.is_finite() && scale > 0.0) {
        return Err(Error::InvalidInput("render scale must be positive".into()));
    }
    let width = (disp_w * scale - 1e-3).ceil().max(1.0);
    let height = (disp_h * scale - 1e-3).ceil().max(1.0);
    if width > MAX_RENDER_SIDE as f32
        || height > MAX_RENDER_SIDE as f32
        || (width as u64) * (height as u64) > MAX_RENDER_PIXELS
    {
        return Err(Error::InvalidInput(format!(
            "rendered page would be {width}x{height} pixels, over the limit"
        )));
    }
    let s = scale * uu;
    // Default user space → device pixels (y down), for each /Rotate.
    let base = match rotate {
        90 => Transform::from_row(0.0, s, s, 0.0, -y0 * s, -x0 * s),
        180 => Transform::from_row(-s, 0.0, 0.0, s, x1 * s, -y0 * s),
        270 => Transform::from_row(0.0, -s, -s, 0.0, y1 * s, x1 * s),
        _ => Transform::from_row(s, 0.0, 0.0, -s, -x0 * s, y1 * s),
    };
    Ok(Layout {
        base,
        width: width as u32,
        height: height as u32,
        scale,
    })
}

impl Document {
    /// Size in pixels of the full raster of `page_number` (1-indexed) for
    /// `opts`, ignoring any region. Use it to plan tiles.
    ///
    /// # Errors
    /// [`Error::PageNotFound`] for a bad page number, [`Error::InvalidInput`]
    /// for a non-positive scale or an empty page box.
    pub fn render_size(&self, page_number: u32, opts: &RenderOptions) -> Result<(u32, u32)> {
        let page_id = self.render_page_id(page_number)?;
        let layout = page_layout(&self.inner, page_id, opts)?;
        Ok((layout.width, layout.height))
    }

    /// Rasterise `page_number` (1-indexed) to RGBA8 pixels.
    ///
    /// Honours the CropBox, `/Rotate` and `/UserUnit`, and draws annotation
    /// appearance streams (highlights, stamps, filled form fields…) unless
    /// [`RenderOptions::with_annotations`] says otherwise. Unsupported features
    /// are skipped and reported in [`RenderedPage::warnings`].
    ///
    /// # Errors
    /// [`Error::PageNotFound`] for a bad page number, [`Error::InvalidInput`]
    /// for a non-positive scale, an empty page box, a raster larger than
    /// [`MAX_RENDER_SIDE`] / [`MAX_RENDER_PIXELS`], or a region outside the
    /// page.
    pub fn render_page(&self, page_number: u32, opts: &RenderOptions) -> Result<RenderedPage> {
        // The rasterizer can panic on extreme geometry. Report that as an
        // error instead of unwinding into the caller (no effect where panics
        // abort, as on wasm32).
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.rasterize_page(page_number, opts)
        }))
        .unwrap_or_else(|_| {
            Err(Error::InvalidInput(format!(
                "page {page_number} has content that cannot be rendered"
            )))
        })
    }

    fn rasterize_page(&self, page_number: u32, opts: &RenderOptions) -> Result<RenderedPage> {
        let page_id = self.render_page_id(page_number)?;
        let layout = page_layout(&self.inner, page_id, opts)?;
        let region = opts
            .region
            .unwrap_or(RenderRegion::new(0, 0, layout.width, layout.height));
        if region.width == 0
            || region.height == 0
            || region
                .x
                .checked_add(region.width)
                .is_none_or(|r| r > layout.width)
            || region
                .y
                .checked_add(region.height)
                .is_none_or(|b| b > layout.height)
        {
            return Err(Error::InvalidInput(format!(
                "render region {region:?} is outside the {}x{} page raster",
                layout.width, layout.height
            )));
        }
        let pixmap = background_pixmap(region.width, region.height, opts.background)
            .ok_or_else(|| Error::InvalidInput("cannot allocate the raster".into()))?;
        let opaque_bg = opts.background.is_some_and(|[.., a]| a == 255);
        let base = layout
            .base
            .post_translate(-(region.x as f32), -(region.y as f32));

        let res = Res::new(&self.inner);
        let resources = page_resources(&res, page_id);
        let local;
        let cache = match opts.cache.as_deref() {
            Some(c) => c,
            None => {
                local = RenderCache::with_limit(usize::MAX);
                &local
            }
        };
        let mut r = Renderer::new(res, pixmap, base, opts.anti_alias, &opts.fonts, cache);
        r.image_decoder = opts.image_decoder.as_deref();
        let (ops, error) = match cache.ops(page_id) {
            Some(hit) => hit,
            None => {
                let data =
                    crate::extract::page_content_streams(&self.inner, page_id).join(&b"\n"[..]);
                let (ops, error) = interp::parse_content(&data);
                let ops = std::sync::Arc::new(ops);
                cache.insert_ops(page_id, ops.clone(), error, data.len());
                (ops, error)
            }
        };
        if error {
            r.warn(None, interp::SYNTAX_ERROR);
        }
        r.run_ops(
            &ops,
            Frame {
                resources: Resources {
                    dict: resources,
                    parent: inherited_resources(&res, page_id),
                },
                base,
            },
        );
        if let Some(page) = self
            .inner
            .get_object(page_id)
            .ok()
            .and_then(|o| o.as_dict().ok())
        {
            r.draw_annotations(page, base, opts.annotations);
        }
        let warnings = std::mem::take(&mut r.warnings.list);
        let mut data = r.target.take();
        if !opaque_bg {
            demultiply(&mut data);
        }
        Ok(RenderedPage {
            width: region.width,
            height: region.height,
            stride: region.width as usize * 4,
            data,
            page_width: layout.width,
            page_height: layout.height,
            scale: layout.scale,
            warnings,
        })
    }

    fn render_page_id(&self, page_number: u32) -> Result<lopdf::ObjectId> {
        crate::extract::find_page(&self.inner, page_number).ok_or(Error::PageNotFound(page_number))
    }
}

/// A new raster filled with `background`, transparent without one.
fn background_pixmap(width: u32, height: u32, background: Option<[u8; 4]>) -> Option<Pixmap> {
    // Opaque white is the usual page: write it once rather than clearing the
    // memory and then filling it pixel by pixel.
    if background == Some([255; 4]) {
        let size = IntSize::from_wh(width, height)?;
        let len = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        return Pixmap::from_vec(vec![255; len], size);
    }
    let mut pixmap = Pixmap::new(width, height)?;
    if let Some([r, g, b, a]) = background {
        pixmap.fill(Color::from_rgba8(r, g, b, a));
    }
    Some(pixmap)
}

/// The page's /Resources, inherited through the page tree.
pub(crate) fn page_resources<'a>(
    res: &Res<'a>,
    page_id: lopdf::ObjectId,
) -> Option<&'a lopdf::Dictionary> {
    let mut id = page_id;
    for _ in 0..32 {
        let dict = res.doc.get_object(id).ok()?.as_dict().ok()?;
        if let Ok(r) = dict.get(b"Resources") {
            return res.dict(r);
        }
        id = dict.get(b"Parent").ok()?.as_reference().ok()?;
    }
    None
}

/// Resources of the nearest ancestor above the node `page_resources`
/// takes them from.
pub(crate) fn inherited_resources<'a>(
    res: &Res<'a>,
    page_id: lopdf::ObjectId,
) -> Option<&'a lopdf::Dictionary> {
    let mut id = page_id;
    let mut found_own = false;
    for _ in 0..32 {
        let dict = res.doc.get_object(id).ok()?.as_dict().ok()?;
        if let Ok(r) = dict.get(b"Resources") {
            if found_own {
                return res.dict(r);
            }
            found_own = true;
        }
        id = dict.get(b"Parent").ok()?.as_reference().ok()?;
    }
    None
}

/// Premultiplied → straight alpha, in place.
fn demultiply(data: &mut [u8]) {
    for px in data.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        if a != 0 && a != 255 {
            for c in &mut px[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}
