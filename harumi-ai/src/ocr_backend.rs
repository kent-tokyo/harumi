//! Text recognition of scanned pages with mojifolia.

use std::path::Path;
use std::sync::Arc;

use harumi::{Document, RenderOptions};
use mojifolia::{Engine, Language, Limits, Options};

use crate::ocr_input::{MojifoliaPage, OcrRegion, PlacedRegion, mojifolia_regions, plain};
use crate::{Error, Result};

/// Local OCR for printed Japanese, Chinese and Korean pages, using
/// [mojifolia](https://crates.io/crates/mojifolia).
///
/// Needs the `ocr-backend` feature, Rust 1.94 and mojifolia's model files, which
/// are [downloaded separately](https://github.com/kent-tokyo/mojifolia#install).
/// Recognition never uses the network. Load once and clone: clones share the models.
///
/// ```no_run
/// use harumi_ai::{InputTextSource, MojifoliaOcr, TranslateOptions, translate_pdf};
/// # async fn run(translator: harumi_ai::providers::EchoTranslator, font: Vec<u8>) -> harumi_ai::Result<()> {
/// let ocr = MojifoliaOcr::from_manifest("models/local-v6.toml")?.with_language("ja")?;
/// let mut opts = TranslateOptions::new("en", translator, font);
/// opts.input_source = InputTextSource::Ocr(ocr);
/// let output = translate_pdf(&std::fs::read("scanned.pdf")?, opts).await?;
/// # Ok(())
/// # }
/// ```
#[derive(Clone)]
pub struct MojifoliaOcr {
    engine: Arc<Engine>,
    options: Options,
    dpi: f32,
}

impl std::fmt::Debug for MojifoliaOcr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MojifoliaOcr")
            .field("options", &self.options)
            .field("dpi", &self.dpi)
            .finish_non_exhaustive()
    }
}

fn ocr_error(e: impl std::fmt::Display) -> Error {
    Error::Ocr(e.to_string())
}

impl MojifoliaOcr {
    /// Load the models listed in a mojifolia manifest, such as `models/local-v6.toml`.
    ///
    /// # Errors
    /// [`Error::Ocr`] when the manifest is invalid or a model file is missing or
    /// does not match its checksum.
    pub fn from_manifest(path: impl AsRef<Path>) -> Result<Self> {
        Ok(Self {
            engine: Arc::new(Engine::from_manifest(path).map_err(ocr_error)?),
            options: Options::default(),
            dpi: 300.0,
        })
    }

    /// Language of the pages: `ja`, `zh-Hans`, `zh-Hant`, `ko` or `auto` (default).
    ///
    /// # Errors
    /// [`Error::Ocr`] for any other value.
    pub fn with_language(mut self, language: &str) -> Result<Self> {
        let language: Language = language.parse().map_err(ocr_error)?;
        self.options = self.options.with_language(language);
        Ok(self)
    }

    /// Detect pages scanned sideways or upside down (default: off). Needs an
    /// orientation model in the manifest. The page's own `/Rotate` is always
    /// taken into account.
    pub fn with_orientation(mut self, on: bool) -> Self {
        self.options = self.options.with_orientation(on);
        self
    }

    /// Resolution at which pages are rendered for recognition (default: 300).
    /// Lowered for pages that would exceed mojifolia's image size limit.
    pub fn with_dpi(mut self, dpi: f32) -> Self {
        self.dpi = dpi;
        self
    }

    /// Recognize every page of a PDF. Returns the 1-based page numbers with their
    /// lines in reading order.
    ///
    /// Regions are in the page's default user space, so they can be passed to
    /// harumi's drawing methods. Lines scored below 0.5 and ruby are left out.
    /// This blocks the thread for the whole recognition.
    ///
    /// # Errors
    /// [`Error::Harumi`] when a page cannot be rendered, [`Error::Ocr`] when
    /// recognition fails.
    pub fn recognize_pdf(&self, pdf: &[u8]) -> Result<Vec<(u32, Vec<OcrRegion>)>> {
        Ok(self
            .recognize_placed(pdf)?
            .into_iter()
            .map(|(page, regions)| (page, plain(regions)))
            .collect())
    }

    pub(crate) fn recognize_placed(&self, pdf: &[u8]) -> Result<Vec<(u32, Vec<PlacedRegion>)>> {
        let doc = Document::from_bytes(pdf)?;
        (1..=doc.page_count())
            .map(|number| Ok((number, self.recognize_page(&doc, number)?)))
            .collect()
    }

    fn recognize_page(&self, doc: &Document, number: u32) -> Result<Vec<PlacedRegion>> {
        let at_72_dpi = doc.render_size(number, &RenderOptions::new())?;
        let scale = (self.dpi / 72.0).min(max_scale(at_72_dpi, self.options.limits));
        let image = doc.render_page(number, &RenderOptions::new().with_scale(scale))?;
        let rgb: Vec<u8> = image
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|px| [px[0], px[1], px[2]])
            .collect();
        let page = self
            .engine
            .recognize_rgb(image.width, image.height, &rgb, &self.options)
            .map_err(|e| Error::Ocr(format!("page {number}: {e}")))?;
        let page: MojifoliaPage =
            serde_json::from_str(&page.to_json().map_err(ocr_error)?).map_err(ocr_error)?;
        Ok(mojifolia_regions(&page, image.pixel_to_page))
    }
}

/// Largest render scale that stays within `limits`, for a page measured at 72 dpi.
fn max_scale((width, height): (u32, u32), limits: Limits) -> f32 {
    let (w, h) = (f64::from(width), f64::from(height));
    let side = f64::from(limits.max_side - 1) / w.max(h);
    let pixels = (limits.max_pixels as f64 / (w * h)).sqrt() * 0.999;
    side.min(pixels) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_pages_are_scaled_down_to_the_limits() {
        let limits = Limits::default();
        for (w, h) in [(595, 842), (14_400, 14_400), (100, 14_400), (20_000, 50)] {
            let scale = max_scale((w, h), limits);
            let (w, h) = ((w as f32 * scale).ceil(), (h as f32 * scale).ceil());
            assert!(w.max(h) <= limits.max_side as f32, "{w}x{h}");
            assert!(
                f64::from(w) * f64::from(h) <= limits.max_pixels as f64,
                "{w}x{h}"
            );
        }
        assert!(max_scale((595, 842), limits) > 300.0 / 72.0);
    }

    #[test]
    fn missing_manifest_is_an_ocr_error() {
        let err = MojifoliaOcr::from_manifest("does-not-exist.toml").unwrap_err();
        assert!(matches!(err, Error::Ocr(_)), "{err}");
    }

    #[test]
    fn output_of_the_engine_model_is_understood() {
        let line = mojifolia::RecognizedLine::text(
            mojifolia::Quad::from_rect(10.0, 20.0, 100.0, 10.0),
            "取り扱い",
        );
        let json = mojifolia::build_page(200, 100, vec![line])
            .to_json()
            .unwrap();
        let regions = crate::ocr_input::ocr_json_to_regions(json.as_bytes(), 200.0, 100.0).unwrap();
        assert_eq!(regions[0].text, "取り扱い");
        assert_eq!(regions[0].bbox, [10.0, 70.0, 100.0, 10.0]);
    }
}
