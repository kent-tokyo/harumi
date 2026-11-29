//! Page rasterisation (`render` feature).
//!
//! [`Document::render_page`] interprets a page's content stream and paints
//! it into an RGBA8 buffer with [tiny-skia](https://docs.rs/tiny-skia), in
//! pure Rust and without C dependencies, so it also works on WASM.

mod color;
mod function;
mod image;
mod interp;
mod obj;
mod shading;
mod text;

use tiny_skia::{Color, Pixmap, Transform};

use crate::Document;
use crate::error::{Error, Result};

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
#[derive(Debug, Clone, PartialEq)]
pub struct RenderOptions {
    scale: f32,
    fit: Option<(u32, u32)>,
    background: Option<[u8; 4]>,
    region: Option<RenderRegion>,
    anti_alias: bool,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            scale: 1.0,
            fit: None,
            background: Some([255, 255, 255, 255]),
            region: None,
            anti_alias: true,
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
    /// Honours the CropBox, `/Rotate` and `/UserUnit`. Unsupported features
    /// are skipped and reported in [`RenderedPage::warnings`].
    ///
    /// # Errors
    /// [`Error::PageNotFound`] for a bad page number, [`Error::InvalidInput`]
    /// for a non-positive scale, an empty page box, a raster larger than
    /// [`MAX_RENDER_SIDE`] / [`MAX_RENDER_PIXELS`], or a region outside the
    /// page.
    pub fn render_page(&self, page_number: u32, opts: &RenderOptions) -> Result<RenderedPage> {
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
        let mut pixmap = Pixmap::new(region.width, region.height)
            .ok_or_else(|| Error::InvalidInput("cannot allocate the raster".into()))?;
        let opaque_bg = match opts.background {
            Some([r, g, b, a]) => {
                pixmap.fill(Color::from_rgba8(r, g, b, a));
                a == 255
            }
            None => false,
        };
        let base = layout
            .base
            .post_translate(-(region.x as f32), -(region.y as f32));

        let res = Res::new(&self.inner);
        let resources = page_resources(&res, page_id);
        let mut r = Renderer::new(res, pixmap, base, opts.anti_alias);
        let data = crate::extract::page_content_streams(&self.inner, page_id).join(&b"\n"[..]);
        r.run(
            &data,
            Frame {
                resources: Resources { dict: resources },
                base,
            },
        );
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
        self.inner
            .get_pages()
            .get(&page_number)
            .copied()
            .ok_or(Error::PageNotFound(page_number))
    }
}

/// The page's /Resources, inherited through the page tree.
fn page_resources<'a>(res: &Res<'a>, page_id: lopdf::ObjectId) -> Option<&'a lopdf::Dictionary> {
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

/// Premultiplied → straight alpha, in place.
fn demultiply(data: &mut [u8]) {
    for px in data.chunks_exact_mut(4) {
        let a = px[3] as u32;
        if a != 0 && a != 255 {
            for c in &mut px[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}
