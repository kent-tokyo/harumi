//! Real-PDF round-trip evaluation: extract -> replace -> save -> re-extract -> render.
//!
//! For each PDF in a corpus directory this tool picks short text targets from
//! the first pages, replaces them with two strategies, reloads the result and
//! records whether the new text is extractable, whether untouched text moved or
//! disappeared, whether page objects (fonts, images, annotations) survived, and
//! how the built-in renderer behaved before and after the edit.
//!
//! The numbers are a reproducible signal for this corpus only; they are not a
//! general accuracy claim.

use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

use harumi::{Document, FallbackFamily, FontFallbacks, RenderOptions, TextFragment, lopdf};
use serde::Serialize;

type AnyError = Box<dyn std::error::Error>;

const MAX_PAGES_PER_DOC: u32 = 3;
const MAX_TARGETS_PER_PAGE: usize = 3;
const RENDER_SCALE: f32 = 1.0;
/// Untouched text counts as moved when its baseline origin shifts more than this.
const DRIFT_TOLERANCE_PT: f32 = 0.05;
/// A pixel counts as changed when any channel differs by more than this.
const PIXEL_TOLERANCE: u8 = 32;
const CJK_FILLER: &[char] = &['検', '証', '置', '換', '済', '文', '字', '列'];

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
enum Strategy {
    /// Re-use the existing font: new text is the old text reversed, so every
    /// glyph is already present in the (possibly subset) font.
    PreserveFont,
    /// Embed a Noto Sans JP subset and write new CJK/Latin text.
    EmbeddedFont,
}

impl Strategy {
    fn key(self) -> &'static str {
        match self {
            Strategy::PreserveFont => "preserve_font",
            Strategy::EmbeddedFont => "embedded_font",
        }
    }
}

#[derive(Debug, Default, Serialize)]
struct ExtractionSummary {
    documents: usize,
    load_errors: usize,
    pages: usize,
    pages_without_text: usize,
    pages_with_cjk_text: usize,
    pages_with_vertical_text: usize,
}

#[derive(Debug, Serialize)]
struct Report {
    tool: &'static str,
    version: u8,
    harumi_version: &'static str,
    corpus_dir: String,
    settings: Settings,
    extraction_summary: ExtractionSummary,
    summary: BTreeMap<String, StrategySummary>,
    render_summary: RenderSummary,
    documents: Vec<DocReport>,
}

#[derive(Debug, Serialize)]
struct Settings {
    max_pages_per_doc: u32,
    max_targets_per_page: usize,
    render_scale: f32,
    drift_tolerance_pt: f32,
    pixel_tolerance: u8,
}

#[derive(Debug, Default, Serialize)]
struct StrategySummary {
    targets: usize,
    matched: usize,
    new_text_extracted: usize,
    missing_chars: usize,
    untouched_fragments: usize,
    untouched_lost: usize,
    untouched_moved: usize,
    max_untouched_drift_pt: f32,
    pages_with_object_loss: usize,
    errors: usize,
    pixels_changed_outside_targets_max: f64,
}

#[derive(Debug, Default, Serialize)]
struct RenderSummary {
    pages: usize,
    failed: usize,
    pages_with_warnings: usize,
    warnings_by_kind: BTreeMap<String, usize>,
    median_ms: f64,
    p95_ms: f64,
}

#[derive(Debug, Serialize)]
struct DocReport {
    file: String,
    bytes: u64,
    page_count: Option<u32>,
    load_error: Option<String>,
    pages: Vec<PageReport>,
}

#[derive(Debug, Serialize)]
struct PageReport {
    page: u32,
    fragments: usize,
    cjk_fragments: usize,
    vertical_fragments: usize,
    render: Option<RenderReport>,
    targets: Vec<Target>,
    strategies: Vec<StrategyReport>,
}

#[derive(Debug, Clone, Serialize)]
struct Target {
    old: String,
    preserve_new: String,
    embedded_new: String,
    cjk: bool,
    vertical: bool,
}

#[derive(Debug, Serialize)]
struct RenderReport {
    ok: bool,
    error: Option<String>,
    elapsed_ms: f64,
    width: u32,
    height: u32,
    warnings: Vec<String>,
}

#[derive(Debug, Serialize)]
struct StrategyReport {
    strategy: Strategy,
    error: Option<String>,
    targets: Vec<TargetResult>,
    untouched_fragments: usize,
    untouched_lost: usize,
    untouched_moved: usize,
    max_untouched_drift_pt: f32,
    objects_before: ObjectCounts,
    objects_after: Option<ObjectCounts>,
    render_after: Option<RenderReport>,
    pixels_changed_outside_targets: Option<f64>,
}

#[derive(Debug, Serialize)]
struct TargetResult {
    old: String,
    new: String,
    matched: usize,
    new_text_extracted: bool,
    missing_chars: Vec<char>,
    error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
struct ObjectCounts {
    fonts: usize,
    xobjects: usize,
    annotations: usize,
}

fn usage() -> ! {
    eprintln!("usage: harumi-real-pdf-roundtrip <corpus-dir> <font.ttf> <output.json>");
    std::process::exit(2);
}

fn main() -> Result<(), AnyError> {
    let mut args = env::args().skip(1);
    let corpus_dir = PathBuf::from(args.next().unwrap_or_else(|| usage()));
    let font_path = PathBuf::from(args.next().unwrap_or_else(|| usage()));
    let output_path = PathBuf::from(args.next().unwrap_or_else(|| usage()));
    let font = fs::read(&font_path)?;
    let font_arc: Arc<[u8]> = Arc::from(font.as_slice());
    let render_opts = RenderOptions::new()
        .with_scale(RENDER_SCALE)
        .with_fallback_fonts(
            FontFallbacks::new()
                .with(FallbackFamily::Gothic, font_arc.clone())
                .with(FallbackFamily::Mincho, font_arc.clone()),
        );

    let mut paths: Vec<PathBuf> = fs::read_dir(&corpus_dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
        })
        .collect();
    paths.sort();

    let mut documents = Vec::new();
    for path in &paths {
        eprintln!("roundtrip: {}", path.display());
        documents.push(evaluate_document(path, &font, &render_opts));
    }

    let mut summary: BTreeMap<String, StrategySummary> = BTreeMap::new();
    let mut render_ms = Vec::new();
    let mut render_summary = RenderSummary::default();
    let mut extraction_summary = ExtractionSummary::default();
    for doc in &documents {
        extraction_summary.documents += 1;
        if doc.load_error.is_some() {
            extraction_summary.load_errors += 1;
        }
        for page in &doc.pages {
            extraction_summary.pages += 1;
            if page.fragments == 0 {
                extraction_summary.pages_without_text += 1;
            }
            if page.cjk_fragments > 0 {
                extraction_summary.pages_with_cjk_text += 1;
            }
            if page.vertical_fragments > 0 {
                extraction_summary.pages_with_vertical_text += 1;
            }
            if let Some(render) = &page.render {
                render_summary.pages += 1;
                if render.ok {
                    render_ms.push(render.elapsed_ms);
                } else {
                    render_summary.failed += 1;
                }
                if !render.warnings.is_empty() {
                    render_summary.pages_with_warnings += 1;
                }
                for w in &render.warnings {
                    *render_summary
                        .warnings_by_kind
                        .entry(warning_kind(w))
                        .or_default() += 1;
                }
            }
            for s in &page.strategies {
                let entry = summary.entry(s.strategy.key().to_string()).or_default();
                if s.error.is_some() {
                    entry.errors += 1;
                }
                for t in &s.targets {
                    entry.targets += 1;
                    if t.matched > 0 {
                        entry.matched += 1;
                    }
                    if t.new_text_extracted {
                        entry.new_text_extracted += 1;
                    }
                    entry.missing_chars += t.missing_chars.len();
                }
                entry.untouched_fragments += s.untouched_fragments;
                entry.untouched_lost += s.untouched_lost;
                entry.untouched_moved += s.untouched_moved;
                entry.max_untouched_drift_pt =
                    entry.max_untouched_drift_pt.max(s.max_untouched_drift_pt);
                if let Some(after) = &s.objects_after
                    && (after.fonts < s.objects_before.fonts
                        || after.xobjects < s.objects_before.xobjects
                        || after.annotations < s.objects_before.annotations)
                {
                    entry.pages_with_object_loss += 1;
                }
                if let Some(px) = s.pixels_changed_outside_targets {
                    entry.pixels_changed_outside_targets_max =
                        entry.pixels_changed_outside_targets_max.max(px);
                }
            }
        }
    }
    render_ms.sort_by(|a, b| a.total_cmp(b));
    render_summary.median_ms = percentile(&render_ms, 0.5);
    render_summary.p95_ms = percentile(&render_ms, 0.95);

    let report = Report {
        tool: "real-pdf-roundtrip",
        version: 1,
        // Overwritten with the measured crate version by scripts/real-pdf-report.py.
        harumi_version: "path dependency",
        corpus_dir: corpus_dir.display().to_string(),
        settings: Settings {
            max_pages_per_doc: MAX_PAGES_PER_DOC,
            max_targets_per_page: MAX_TARGETS_PER_PAGE,
            render_scale: RENDER_SCALE,
            drift_tolerance_pt: DRIFT_TOLERANCE_PT,
            pixel_tolerance: PIXEL_TOLERANCE,
        },
        extraction_summary,
        summary,
        render_summary,
        documents,
    };
    fs::write(&output_path, serde_json::to_string_pretty(&report)? + "\n")?;
    eprintln!("roundtrip report: {}", output_path.display());
    Ok(())
}

fn percentile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f64 * q).round() as usize;
    sorted[idx]
}

/// Collapses a warning message into a stable bucket (drops numbers and names).
fn warning_kind(message: &str) -> String {
    let head: String = message
        .split([':', '(', '/'])
        .next()
        .unwrap_or(message)
        .chars()
        .filter(|c| !c.is_ascii_digit())
        .collect();
    head.trim().to_string()
}

fn evaluate_document(path: &Path, font: &[u8], render_opts: &RenderOptions) -> DocReport {
    let file = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            return DocReport {
                file,
                bytes: 0,
                page_count: None,
                load_error: Some(e.to_string()),
                pages: vec![],
            };
        }
    };
    let doc = match Document::from_bytes(&bytes) {
        Ok(d) => d,
        Err(e) => {
            return DocReport {
                file,
                bytes: bytes.len() as u64,
                page_count: None,
                load_error: Some(e.to_string()),
                pages: vec![],
            };
        }
    };
    let page_count = doc.page_count();
    let mut pages = Vec::new();
    for page in 1..=page_count.min(MAX_PAGES_PER_DOC) {
        pages.push(evaluate_page(&doc, &bytes, page, font, render_opts));
    }
    DocReport {
        file,
        bytes: bytes.len() as u64,
        page_count: Some(page_count),
        load_error: None,
        pages,
    }
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0xFF66..=0xFF9F)
}

fn is_vertical(f: &TextFragment) -> bool {
    let r = f.rotation_degrees.rem_euclid(360.0);
    (r - 90.0).abs() < 1.0 || (r - 270.0).abs() < 1.0
}

/// Picks a run of 2–4 CJK characters, or a 4–6 letter ASCII word.
fn pick_target(text: &str) -> Option<(String, bool)> {
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if is_cjk(chars[i]) {
            let start = i;
            while i < chars.len() && is_cjk(chars[i]) {
                i += 1;
            }
            if i - start >= 2 {
                let end = (start + 4).min(i);
                return Some((chars[start..end].iter().collect(), true));
            }
        } else {
            i += 1;
        }
    }
    for word in text.split(|c: char| !c.is_ascii_alphabetic()) {
        if word.len() >= 4 {
            return Some((word.chars().take(6).collect(), false));
        }
    }
    None
}

fn reversed_distinct(old: &str) -> Option<String> {
    let rev: String = old.chars().rev().collect();
    (rev != old).then_some(rev)
}

fn embedded_replacement(old: &str, cjk: bool) -> String {
    let n = old.chars().count();
    if cjk {
        CJK_FILLER.iter().cycle().take(n).collect()
    } else {
        "Harumi".chars().cycle().take(n).collect()
    }
}

fn compact(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

fn evaluate_page(
    doc: &Document,
    bytes: &[u8],
    page: u32,
    font: &[u8],
    render_opts: &RenderOptions,
) -> PageReport {
    let fragments = doc.extract_text_runs(page).unwrap_or_default();
    let cjk_fragments = fragments
        .iter()
        .filter(|f| f.text.chars().any(is_cjk))
        .count();
    let vertical_fragments = fragments.iter().filter(|f| is_vertical(f)).count();
    let render_before = render(doc, page, render_opts);

    // Pick distinct targets whose text occurs once on the page, so the
    // replacement does not touch other fragments by accident.
    let page_text = compact(
        &fragments
            .iter()
            .map(|f| f.text.as_str())
            .collect::<String>(),
    );
    let mut targets: Vec<(Target, usize)> = Vec::new();
    for (idx, f) in fragments.iter().enumerate() {
        if targets.len() >= MAX_TARGETS_PER_PAGE || f.invisible {
            continue;
        }
        let Some((old, cjk)) = pick_target(&f.text) else {
            continue;
        };
        if page_text.matches(old.as_str()).count() != 1
            || targets
                .iter()
                .any(|(t, _)| t.old.contains(&old) || old.contains(&t.old))
        {
            continue;
        }
        let Some(preserve_new) = reversed_distinct(&old) else {
            continue;
        };
        let embedded_new = embedded_replacement(&old, cjk);
        targets.push((
            Target {
                old,
                preserve_new,
                embedded_new,
                cjk,
                vertical: is_vertical(f),
            },
            idx,
        ));
    }

    let objects_before = object_counts(bytes, page).unwrap_or_default();
    let mut strategies = Vec::new();
    if !targets.is_empty() {
        for strategy in [Strategy::PreserveFont, Strategy::EmbeddedFont] {
            strategies.push(run_strategy(
                strategy,
                bytes,
                page,
                font,
                &fragments,
                &targets,
                objects_before.clone(),
                render_before.as_ref().map(|(_, px)| px),
                render_opts,
            ));
        }
    }

    PageReport {
        page,
        fragments: fragments.len(),
        cjk_fragments,
        vertical_fragments,
        render: render_before.map(|(r, _)| r),
        targets: targets.into_iter().map(|(t, _)| t).collect(),
        strategies,
    }
}

struct Pixels {
    width: u32,
    height: u32,
    data: Vec<u8>,
    scale: f32,
    page_height_pt: f32,
}

fn render(doc: &Document, page: u32, opts: &RenderOptions) -> Option<(RenderReport, Pixels)> {
    let started = Instant::now();
    match doc.render_page(page, opts) {
        Ok(r) => {
            let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
            let report = RenderReport {
                ok: true,
                error: None,
                elapsed_ms,
                width: r.width,
                height: r.height,
                warnings: r.warnings.iter().map(|w| w.message.clone()).collect(),
            };
            let px = Pixels {
                width: r.width,
                height: r.height,
                page_height_pt: r.page_height as f32 / r.scale,
                scale: r.scale,
                data: r.data,
            };
            Some((report, px))
        }
        Err(e) => Some((
            RenderReport {
                ok: false,
                error: Some(e.to_string()),
                elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
                width: 0,
                height: 0,
                warnings: vec![],
            },
            Pixels {
                width: 0,
                height: 0,
                data: vec![],
                scale: RENDER_SCALE,
                page_height_pt: 0.0,
            },
        )),
    }
}

#[allow(clippy::too_many_arguments)]
fn run_strategy(
    strategy: Strategy,
    bytes: &[u8],
    page: u32,
    font: &[u8],
    before: &[TextFragment],
    targets: &[(Target, usize)],
    objects_before: ObjectCounts,
    pixels_before: Option<&Pixels>,
    render_opts: &RenderOptions,
) -> StrategyReport {
    let mut report = StrategyReport {
        strategy,
        error: None,
        targets: Vec::new(),
        untouched_fragments: 0,
        untouched_lost: 0,
        untouched_moved: 0,
        max_untouched_drift_pt: 0.0,
        objects_before,
        objects_after: None,
        render_after: None,
        pixels_changed_outside_targets: None,
    };
    let result = (|| -> Result<Vec<u8>, harumi::Error> {
        let mut doc = Document::from_bytes(bytes)?;
        let handle = match strategy {
            Strategy::EmbeddedFont => Some(doc.embed_font(font)?),
            Strategy::PreserveFont => None,
        };
        for (t, _) in targets {
            let new = match strategy {
                Strategy::PreserveFont => &t.preserve_new,
                Strategy::EmbeddedFont => &t.embedded_new,
            };
            let mut p = doc.page(page)?;
            let outcome = match handle {
                Some(h) => p.replace_text(&t.old, new, h),
                None => p.replace_text_preserve_font(&t.old, new),
            };
            let (matched, error) = match outcome {
                Ok(n) => (n, None),
                Err(e) => (0, Some(e.to_string())),
            };
            report.targets.push(TargetResult {
                old: t.old.clone(),
                new: new.clone(),
                matched,
                new_text_extracted: false,
                missing_chars: vec![],
                error,
            });
        }
        doc.save_to_bytes()
    })();
    let out = match result {
        Ok(out) => out,
        Err(e) => {
            report.error = Some(e.to_string());
            return report;
        }
    };
    let after_doc = match Document::from_bytes(&out) {
        Ok(d) => d,
        Err(e) => {
            report.error = Some(format!("reload failed: {e}"));
            return report;
        }
    };
    let after = after_doc.extract_text_runs(page).unwrap_or_default();
    let after_text = compact(&after.iter().map(|f| f.text.as_str()).collect::<String>());
    for t in &mut report.targets {
        if t.matched == 0 {
            continue;
        }
        t.new_text_extracted = after_text.contains(&t.new);
        t.missing_chars = t.new.chars().filter(|c| !after_text.contains(*c)).collect();
    }

    // Untouched fragments: text that contains no target must keep its origin.
    let target_idx: Vec<usize> = targets.iter().map(|(_, i)| *i).collect();
    for (idx, f) in before.iter().enumerate() {
        if target_idx.contains(&idx)
            || f.text.trim().is_empty()
            || targets.iter().any(|(t, _)| f.text.contains(&t.old))
        {
            continue;
        }
        report.untouched_fragments += 1;
        let best = after
            .iter()
            .filter(|a| a.text == f.text)
            .map(|a| ((a.x - f.x).powi(2) + (a.y - f.y).powi(2)).sqrt())
            .min_by(|a, b| a.total_cmp(b));
        match best {
            None => report.untouched_lost += 1,
            Some(d) => {
                if d > DRIFT_TOLERANCE_PT {
                    report.untouched_moved += 1;
                }
                report.max_untouched_drift_pt = report.max_untouched_drift_pt.max(d);
            }
        }
    }

    report.objects_after = object_counts(&out, page);
    if let Some((r, px_after)) = render(&after_doc, page, render_opts) {
        if let Some(px_before) = pixels_before {
            report.pixels_changed_outside_targets = changed_outside(
                px_before,
                &px_after,
                targets.iter().map(|(_, i)| &before[*i]),
            );
        }
        report.render_after = Some(r);
    }
    report
}

/// Fraction of pixels outside the target fragments' boxes that changed.
fn changed_outside<'a>(
    a: &Pixels,
    b: &Pixels,
    targets: impl Iterator<Item = &'a TextFragment>,
) -> Option<f64> {
    if a.width == 0 || a.width != b.width || a.height != b.height {
        return None;
    }
    // Mask each target fragment's line box, widened to the right so a longer
    // replacement or a width-compensation kern on the same line is excluded.
    let masks: Vec<(i64, i64, i64, i64)> = targets
        .map(|f| {
            let s = a.scale;
            let pad = f.font_size.max(4.0);
            let x0 = ((f.x - pad) * s).floor() as i64;
            let x1 = ((f.x + f.width * 2.0 + pad * 4.0) * s).ceil() as i64;
            let top = a.page_height_pt - (f.y + f.font_size + pad);
            let bottom = a.page_height_pt - (f.y - f.font_size * 0.5 - pad);
            if is_vertical(f) {
                // Vertical runs grow downward from the origin; mask the column.
                let x0 = ((f.x - f.font_size - pad) * s).floor() as i64;
                let x1 = ((f.x + f.font_size + pad) * s).ceil() as i64;
                (x0, x1, 0, a.height as i64)
            } else {
                (x0, x1, (top * s).floor() as i64, (bottom * s).ceil() as i64)
            }
        })
        .collect();
    let (mut changed, mut total) = (0u64, 0u64);
    for y in 0..a.height as i64 {
        for x in 0..a.width as i64 {
            if masks
                .iter()
                .any(|&(x0, x1, y0, y1)| x >= x0 && x < x1 && y >= y0 && y < y1)
            {
                continue;
            }
            total += 1;
            let i = ((y as usize * a.width as usize) + x as usize) * 4;
            if (0..4).any(|c| a.data[i + c].abs_diff(b.data[i + c]) > PIXEL_TOLERANCE) {
                changed += 1;
            }
        }
    }
    (total > 0).then(|| changed as f64 / total as f64)
}

/// Counts the page's font and XObject resources and annotations.
fn object_counts(bytes: &[u8], page: u32) -> Option<ObjectCounts> {
    let doc = lopdf::Document::load_mem(bytes).ok()?;
    let page_id = *doc.get_pages().get(&page)?;
    let page_dict = doc.get_object(page_id).ok()?.as_dict().ok()?;
    let resources = resolve_dict(&doc, page_dict.get(b"Resources").ok())
        .or_else(|| inherited_resources(&doc, page_dict));
    let count = |key: &[u8]| {
        resources
            .and_then(|r| resolve_dict(&doc, r.get(key).ok()))
            .map_or(0, |d| d.len())
    };
    let annotations = match page_dict.get(b"Annots") {
        Ok(lopdf::Object::Array(a)) => a.len(),
        Ok(lopdf::Object::Reference(id)) => doc
            .get_object(*id)
            .ok()
            .and_then(|o| o.as_array().ok())
            .map_or(0, |a| a.len()),
        _ => 0,
    };
    Some(ObjectCounts {
        fonts: count(b"Font"),
        xobjects: count(b"XObject"),
        annotations,
    })
}

fn resolve_dict<'a>(
    doc: &'a lopdf::Document,
    obj: Option<&'a lopdf::Object>,
) -> Option<&'a lopdf::Dictionary> {
    match obj? {
        lopdf::Object::Dictionary(d) => Some(d),
        lopdf::Object::Reference(id) => doc.get_object(*id).ok()?.as_dict().ok(),
        _ => None,
    }
}

fn inherited_resources<'a>(
    doc: &'a lopdf::Document,
    page: &'a lopdf::Dictionary,
) -> Option<&'a lopdf::Dictionary> {
    let mut node = page;
    for _ in 0..32 {
        let parent = node.get(b"Parent").ok()?.as_reference().ok()?;
        node = doc.get_object(parent).ok()?.as_dict().ok()?;
        if let Some(r) = resolve_dict(doc, node.get(b"Resources").ok()) {
            return Some(r);
        }
    }
    None
}
