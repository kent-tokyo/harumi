// ocr_input.rs — OCR JSON → OcrRegion conversion (mojifolia and HierText formats)

use crate::{Error, Result};
use serde::Deserialize;
use std::collections::HashSet;

/// Minimum confidence of a HierText word or a mojifolia line to be used.
const MIN_CONFIDENCE: f32 = 0.50;

// ── mojifolia JSON (`mojifolia recognize --format json`) ─────────────────────

/// The parts of a mojifolia page that are needed here.
#[derive(Deserialize)]
pub(crate) struct MojifoliaPage {
    page_number: u32,
    width: u32,
    height: u32,
    lines: Vec<MojifoliaLine>,
}

#[derive(Deserialize)]
struct MojifoliaLine {
    /// Clockwise from the local top left, in pixels.
    quad: [MojifoliaPoint; 4],
    direction: MojifoliaDirection,
    reading_order: usize,
    /// Set for ruby and zhuyin, which annotate another line.
    parent: Option<serde::de::IgnoredAny>,
    text: String,
    score: Option<MojifoliaScore>,
}

#[derive(Deserialize, Clone, Copy)]
struct MojifoliaPoint {
    x: f32,
    y: f32,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum MojifoliaDirection {
    Horizontal,
    Vertical,
}

#[derive(Deserialize)]
struct MojifoliaScore {
    value: f32,
}

// ── HierText JSON ────────────────────────────────────────────────────────────

#[derive(Deserialize)]
pub(crate) struct OcrsRoot {
    /// Optional 1-based destination PDF page.  When absent in a multi-page payload,
    /// the object's array position determines the page.
    #[serde(default, alias = "page_num")]
    pub page: Option<u32>,
    pub image_width: u32,
    pub image_height: u32,
    pub paragraphs: Vec<OcrsParagraph>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum OcrPage {
    HierText(OcrsRoot),
    Mojifolia(MojifoliaPage),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum OcrInput {
    Single(OcrPage),
    Document { pages: Vec<OcrPage> },
    PageList(Vec<OcrPage>),
}

#[derive(Deserialize)]
pub(crate) struct OcrsParagraph {
    pub lines: Vec<OcrsLine>,
}

#[derive(Deserialize)]
pub(crate) struct OcrsLine {
    pub words: Vec<OcrsWord>,
}

#[derive(Deserialize)]
pub(crate) struct OcrsWord {
    pub text: String,
    pub confidence: f32,
    /// 4 corners: [bottom-right, bottom-left, top-left, top-right] (pixel coords).
    pub vertices: Vec<[u32; 2]>,
}

// ── Output type ───────────────────────────────────────────────────────────────

/// One recognized line of text.
///
/// Coordinates are in PDF points (`[x, y, width, height]`, origin bottom-left).
#[derive(Debug, Clone)]
pub struct OcrRegion {
    /// Text of the line. The words of a HierText line are joined with spaces.
    pub text: String,
    /// Bounding box in PDF points: `[x, y, width, height]`.
    pub bbox: [f32; 4],
    /// Confidence from 0.0 to 1.0: the line score of mojifolia (1.0 when it
    /// gives none) or the mean over the words of a HierText line.
    pub confidence: f32,
}

/// A region and the direction its text runs on the page.
pub(crate) struct PlacedRegion {
    pub region: OcrRegion,
    /// Counter-clockwise degrees from the x axis: 0, 90, 180 or 270.
    pub angle: u16,
}

// ── Conversion ────────────────────────────────────────────────────────────────

fn parse<'a, T: Deserialize<'a>>(json: &'a [u8]) -> Result<T> {
    serde_json::from_slice(json)
        .map_err(|e| Error::Translator(format!("OCR JSON parse error: {e}")))
}

/// Parse the OCR JSON of one page, in mojifolia or HierText format, and convert
/// pixel coordinates to PDF points.
///
/// - Each recognized line becomes one region.
/// - HierText words and mojifolia lines with a confidence below 0.5 are left out.
/// - Lines without text, and the ruby and zhuyin lines of mojifolia, are dropped.
///
/// `page_w` and `page_h` are the PDF page dimensions in points (from `page.size()`).
pub fn ocr_json_to_regions(json: &[u8], page_w: f32, page_h: f32) -> Result<Vec<OcrRegion>> {
    let page: OcrPage = parse(json)?;
    Ok(plain(page_to_regions(&page, page_w, page_h)?))
}

/// Parse one OCR page object, a `{"pages": [...]}` document, or an array of page
/// objects and map every OCR page to a PDF page.
///
/// A HierText page may contain an explicit 1-based `page`/`page_num`; otherwise
/// its position in the payload is used. mojifolia numbers every image 1, so a
/// `page_number` of 1 also means the position in the payload. Duplicate and
/// out-of-range pages are rejected.
pub fn ocr_json_to_page_regions(
    json: &[u8],
    page_sizes: &[(f32, f32)],
) -> Result<Vec<(u32, Vec<OcrRegion>)>> {
    Ok(ocr_json_to_placed_regions(json, page_sizes)?
        .into_iter()
        .map(|(page, regions)| (page, plain(regions)))
        .collect())
}

pub(crate) fn plain(regions: Vec<PlacedRegion>) -> Vec<OcrRegion> {
    regions.into_iter().map(|r| r.region).collect()
}

pub(crate) fn ocr_json_to_placed_regions(
    json: &[u8],
    page_sizes: &[(f32, f32)],
) -> Result<Vec<(u32, Vec<PlacedRegion>)>> {
    let pages = match parse(json)? {
        OcrInput::Single(page) => vec![page],
        OcrInput::Document { pages } | OcrInput::PageList(pages) => pages,
    };

    let mut seen = HashSet::new();
    let mut result = Vec::with_capacity(pages.len());
    for (index, ocr_page) in pages.iter().enumerate() {
        let explicit = match ocr_page {
            OcrPage::HierText(root) => root.page,
            OcrPage::Mojifolia(page) => Some(page.page_number).filter(|&n| n != 1),
        };
        let page = explicit.unwrap_or(index as u32 + 1);
        if page == 0 || page as usize > page_sizes.len() {
            return Err(Error::Translator(format!(
                "OCR JSON page {page} is outside PDF page range 1..={}",
                page_sizes.len()
            )));
        }
        if !seen.insert(page) {
            return Err(Error::Translator(format!(
                "OCR JSON contains duplicate page {page}"
            )));
        }
        let (page_w, page_h) = page_sizes[page as usize - 1];
        result.push((page, page_to_regions(ocr_page, page_w, page_h)?));
    }
    result.sort_by_key(|(page, _)| *page);
    Ok(result)
}

fn page_to_regions(page: &OcrPage, page_w: f32, page_h: f32) -> Result<Vec<PlacedRegion>> {
    match page {
        OcrPage::HierText(root) => Ok(root_to_regions(root, page_w, page_h)?
            .into_iter()
            .map(|region| PlacedRegion { region, angle: 0 })
            .collect()),
        OcrPage::Mojifolia(page) => {
            if page.width == 0 || page.height == 0 {
                return Err(Error::Translator(
                    "OCR JSON: width / height must be non-zero".into(),
                ));
            }
            let scale_x = page_w / page.width as f32;
            let scale_y = page_h / page.height as f32;
            Ok(mojifolia_regions(
                page,
                [scale_x, 0.0, 0.0, -scale_y, 0.0, page_h],
            ))
        }
    }
}

/// Convert mojifolia lines with the pixel → page matrix `m` (`[a, b, c, d, e, f]`).
pub(crate) fn mojifolia_regions(page: &MojifoliaPage, m: [f32; 6]) -> Vec<PlacedRegion> {
    let mut lines: Vec<&MojifoliaLine> = page.lines.iter().collect();
    lines.sort_by_key(|l| l.reading_order);
    lines
        .into_iter()
        .filter_map(|line| {
            let confidence = line.score.as_ref().map_or(1.0, |s| s.value);
            if line.parent.is_some() || line.text.trim().is_empty() || confidence < MIN_CONFIDENCE {
                return None;
            }
            let corners = line.quad.map(|p| {
                (
                    m[0] * p.x + m[2] * p.y + m[4],
                    m[1] * p.x + m[3] * p.y + m[5],
                )
            });
            let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            for (x, y) in corners {
                (x0, y0) = (x0.min(x), y0.min(y));
                (x1, y1) = (x1.max(x), y1.max(y));
            }
            // Text runs along the local top edge, or down the local left edge
            // of a vertical line. Snapped to the nearest axis.
            let end = match line.direction {
                MojifoliaDirection::Horizontal => corners[1],
                MojifoliaDirection::Vertical => corners[3],
            };
            let (dx, dy) = (end.0 - corners[0].0, end.1 - corners[0].1);
            let angle = match (dx.abs() >= dy.abs(), dx >= 0.0, dy >= 0.0) {
                (true, true, _) => 0,
                (true, false, _) => 180,
                (false, _, true) => 90,
                (false, _, false) => 270,
            };
            Some(PlacedRegion {
                region: OcrRegion {
                    text: line.text.clone(),
                    bbox: [x0, y0, (x1 - x0).max(1.0), (y1 - y0).max(1.0)],
                    confidence,
                },
                angle,
            })
        })
        .collect()
}

fn root_to_regions(root: &OcrsRoot, page_w: f32, page_h: f32) -> Result<Vec<OcrRegion>> {
    let (img_w, img_h) = (root.image_width, root.image_height);
    if img_w == 0 || img_h == 0 {
        return Err(Error::Translator(
            "OCR JSON: image_width / image_height must be non-zero".into(),
        ));
    }

    let scale_x = page_w / img_w as f32;
    let scale_y = page_h / img_h as f32;

    let mut regions = Vec::new();

    for para in &root.paragraphs {
        for line in &para.lines {
            let mut words_text = Vec::new();
            let mut conf_sum = 0.0f32;
            let mut conf_count = 0u32;

            // Axis-aligned bbox across all qualifying words in this line.
            let mut min_x = f32::MAX;
            let mut min_y = f32::MAX; // image coords (top = small y)
            let mut max_x = f32::MIN;
            let mut max_y = f32::MIN; // image coords (bottom = large y)

            for word in &line.words {
                if word.confidence < MIN_CONFIDENCE
                    || word.text.trim().is_empty()
                    || word.vertices.len() < 4
                {
                    continue;
                }

                words_text.push(word.text.as_str());
                conf_sum += word.confidence;
                conf_count += 1;

                for [x, y] in &word.vertices {
                    let xf = *x as f32;
                    let yf = *y as f32;
                    if xf < min_x {
                        min_x = xf;
                    }
                    if xf > max_x {
                        max_x = xf;
                    }
                    if yf < min_y {
                        min_y = yf;
                    }
                    if yf > max_y {
                        max_y = yf;
                    }
                }
            }

            if words_text.is_empty() {
                continue;
            }

            let text = words_text.join(" ");
            let confidence = conf_sum / conf_count as f32;

            // Convert from image coords (top-left, Y down) to PDF coords (bottom-left, Y up).
            let pdf_x = min_x * scale_x;
            let pdf_y = page_h - max_y * scale_y; // bottom of line in PDF space
            let pdf_w = (max_x - min_x) * scale_x;
            let pdf_h = (max_y - min_y) * scale_y;

            regions.push(OcrRegion {
                text,
                bbox: [pdf_x, pdf_y, pdf_w.max(1.0), pdf_h.max(4.0)],
                confidence,
            });
        }
    }

    Ok(regions)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page_json(page: Option<u32>, text: &str) -> serde_json::Value {
        let mut value = serde_json::json!({
            "image_width": 100,
            "image_height": 200,
            "paragraphs": [{
                "lines": [{
                    "words": [{
                        "text": text,
                        "confidence": 0.9,
                        "vertices": [[10, 20], [30, 20], [30, 40], [10, 40]]
                    }]
                }]
            }]
        });
        if let Some(page) = page {
            value["page"] = serde_json::json!(page);
        }
        value
    }

    fn mojifolia_json() -> Vec<u8> {
        include_bytes!("../tests/fixtures/mojifolia_page.json").to_vec()
    }

    #[test]
    fn mojifolia_lines_become_regions_in_reading_order() {
        // 200 x 100 px on a 400 x 100 pt page.
        let regions = ocr_json_to_regions(&mojifolia_json(), 400.0, 100.0).unwrap();
        let texts: Vec<_> = regions.iter().map(|r| r.text.as_str()).collect();
        // Ruby, a low score and an empty line are left out.
        assert_eq!(texts, ["請求書", "縦書き"]);
        assert_eq!(regions[0].bbox, [20.0, 70.0, 160.0, 20.0]);
        assert_eq!(regions[0].confidence, 0.75);
        assert_eq!(regions[1].confidence, 1.0);
    }

    #[test]
    fn mojifolia_text_direction_follows_the_page_matrix() {
        let page: MojifoliaPage = parse(&mojifolia_json()).unwrap();
        let angles = |m| -> Vec<u16> {
            mojifolia_regions(&page, m)
                .iter()
                .map(|r| r.angle)
                .collect()
        };
        assert_eq!(angles([1.0, 0.0, 0.0, -1.0, 0.0, 100.0]), [0, 270]);
        // A page with /Rotate 90: pixel x runs up the unrotated page.
        assert_eq!(angles([0.0, 1.0, 1.0, 0.0, 0.0, 0.0]), [90, 0]);
    }

    #[test]
    fn mojifolia_pages_use_their_position() {
        let page: serde_json::Value = serde_json::from_slice(&mojifolia_json()).unwrap();
        let sizes = [(200.0, 100.0), (200.0, 100.0)];
        let both = serde_json::json!([page, page]).to_string();
        let pages = ocr_json_to_page_regions(both.as_bytes(), &sizes).unwrap();
        assert_eq!(pages.iter().map(|p| p.0).collect::<Vec<_>>(), [1, 2]);

        let mut second = page;
        second["page_number"] = serde_json::json!(2);
        let pages = ocr_json_to_page_regions(second.to_string().as_bytes(), &sizes).unwrap();
        assert_eq!(pages[0].0, 2);
    }

    #[test]
    fn multipage_envelope_maps_explicit_pages() {
        let json = serde_json::json!({
            "pages": [page_json(Some(2), "two"), page_json(Some(1), "one")]
        });
        let pages = ocr_json_to_page_regions(
            json.to_string().as_bytes(),
            &[(100.0, 200.0), (200.0, 400.0)],
        )
        .unwrap();
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0].0, 1);
        assert_eq!(pages[0].1[0].text, "one");
        assert_eq!(pages[1].0, 2);
        assert_eq!(pages[1].1[0].text, "two");
        assert_eq!(pages[1].1[0].bbox, [20.0, 320.0, 40.0, 40.0]);
    }

    #[test]
    fn multipage_array_uses_array_order() {
        let json = serde_json::json!([page_json(None, "one"), page_json(None, "two")]);
        let pages = ocr_json_to_page_regions(
            json.to_string().as_bytes(),
            &[(100.0, 200.0), (100.0, 200.0)],
        )
        .unwrap();
        assert_eq!(pages.iter().map(|p| p.0).collect::<Vec<_>>(), vec![1, 2]);
    }

    #[test]
    fn multipage_rejects_duplicate_and_out_of_range_pages() {
        let duplicate = serde_json::json!({
            "pages": [page_json(Some(1), "one"), page_json(Some(1), "again")]
        });
        assert!(
            ocr_json_to_page_regions(
                duplicate.to_string().as_bytes(),
                &[(100.0, 200.0), (100.0, 200.0)],
            )
            .unwrap_err()
            .to_string()
            .contains("duplicate page 1")
        );

        let out_of_range = serde_json::json!({"pages": [page_json(Some(3), "three")]});
        assert!(
            ocr_json_to_page_regions(
                out_of_range.to_string().as_bytes(),
                &[(100.0, 200.0), (100.0, 200.0)],
            )
            .unwrap_err()
            .to_string()
            .contains("outside PDF page range")
        );
    }
}
