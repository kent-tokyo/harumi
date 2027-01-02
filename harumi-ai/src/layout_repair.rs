use std::{sync::LazyLock, time::Duration};

use async_trait::async_trait;
use harumi::{Document, FontFallbacks, RenderOptions};
use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// Controls post-translation layout repair.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum LayoutRepairMode {
    /// Do not run AI layout repair.
    Off,
    /// Repair using geometry diagnostics only.
    GeometryOnly,
    /// Repair with geometry first, then use vision only for pages that still fail.
    #[default]
    GeometryThenVision,
    /// Rasterize and compare every page with a vision provider.
    VisionAllPages,
}

/// Options for rendering the pages sent to a [`VisionProvider`].
#[derive(Debug, Clone)]
pub struct RasterizeOptions {
    /// Output image resolution.
    pub dpi: u32,
    /// How long to wait for one page before skipping it.
    pub timeout_per_page: Duration,
}

impl Default for RasterizeOptions {
    fn default() -> Self {
        Self {
            dpi: 144,
            timeout_per_page: Duration::from_secs(30),
        }
    }
}

/// One replacement text returned by a geometry or vision repair pass.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LayoutCorrection {
    /// 1-based page number.
    pub page: u32,
    /// Line or region id on that page.
    pub id: usize,
    /// Corrected translated text.
    pub text: String,
    /// Provider-supplied reason, if available.
    #[serde(default)]
    pub reason: Option<String>,
}

/// Input sent to a vision repair provider for one page.
pub struct VisionRepairRequest<'a> {
    /// 1-based page number.
    pub page: u32,
    /// PNG rendering of the source page.
    pub source_png: &'a [u8],
    /// PNG rendering of the translated page.
    pub translated_png: &'a [u8],
    /// Geometry issue JSON for this page.
    pub geometry_issues_json: &'a str,
    /// Target language tag.
    pub target_lang: &'a str,
    /// Optional source language tag.
    pub source_lang: Option<&'a str>,
}

/// Provider-agnostic vision repair interface.
#[async_trait]
pub trait VisionProvider: Send + Sync {
    /// Return corrected translations for layout issues visible on the page.
    async fn repair_layout(
        &self,
        request: VisionRepairRequest<'_>,
    ) -> Result<Vec<LayoutCorrection>>;
}

/// Render one PDF page to PNG with harumi's own renderer.
pub(crate) async fn rasterize_page_png(
    pdf_bytes: &[u8],
    page: u32,
    options: &RasterizeOptions,
) -> Result<Vec<u8>> {
    let pdf = pdf_bytes.to_vec();
    let scale = options.dpi as f32 / 72.0;
    let render = tokio::task::spawn_blocking(move || render_page_png(&pdf, page, scale));
    match tokio::time::timeout(options.timeout_per_page, render).await {
        Ok(joined) => {
            joined.map_err(|e| Error::Translator(format!("rendering page {page} failed: {e}")))?
        }
        Err(_) => Err(Error::Translator(format!(
            "timed out rendering page {page}"
        ))),
    }
}

fn render_page_png(pdf: &[u8], page: u32, scale: f32) -> Result<Vec<u8>> {
    // Fonts the PDF names but does not embed come from the system.
    static SYSTEM_FONTS: LazyLock<FontFallbacks> = LazyLock::new(FontFallbacks::from_system);

    let options = RenderOptions::new()
        .with_scale(scale)
        .with_fallback_fonts(SYSTEM_FONTS.clone());
    let image = Document::from_bytes(pdf)?.render_page(page, &options)?;
    // The background is opaque white, so the alpha channel carries nothing.
    let rgb: Vec<u8> = image
        .data
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|px| [px[0], px[1], px[2]])
        .collect();

    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, image.width, image.height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(&rgb))
        .map_err(|e| Error::Translator(format!("cannot encode page {page} as PNG: {e}")))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one_page_pdf() -> Vec<u8> {
        let mut doc = Document::new((595.0, 842.0)).unwrap();
        doc.page(1)
            .unwrap()
            .add_rect([0.0, 0.0, 300.0, 842.0], [0.0, 0.0, 0.0], 1.0)
            .unwrap();
        doc.save_to_bytes().unwrap()
    }

    #[tokio::test]
    async fn page_is_rendered_to_png_at_the_requested_dpi() {
        let options = RasterizeOptions::default();
        let png = rasterize_page_png(&one_page_pdf(), 1, &options)
            .await
            .unwrap();
        let mut reader = png::Decoder::new(&png[..]).read_info().unwrap();
        let mut rgb = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut rgb).unwrap();
        assert!((1189..=1192).contains(&info.width), "{}", info.width);
        assert!((1682..=1685).contains(&info.height), "{}", info.height);
        let row = &rgb[info.line_size * 800..][..info.line_size];
        assert_eq!(row[300..303], [0, 0, 0]);
        assert_eq!(row[info.line_size - 30..][..3], [255, 255, 255]);
    }

    #[tokio::test]
    async fn missing_page_is_an_error() {
        let options = RasterizeOptions::default();
        assert!(
            rasterize_page_png(&one_page_pdf(), 9, &options)
                .await
                .is_err()
        );
    }
}
