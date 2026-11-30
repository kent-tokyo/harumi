//! Same-corpus page rendering comparison: harumi vs Pdfium vs Poppler.
//!
//! Every page (up to a per-document limit) is rendered by harumi at a fixed
//! scale, then by Pdfium (`pdfium-render`) and Poppler (`pdftoppm`) at
//! exactly the same pixel size. The three rasters are compared pairwise with
//! SSIM over luma (8×8 blocks) and with the share of pixels whose largest
//! channel difference exceeds a threshold.
//!
//! There is no ground truth, so besides "how close is harumi to Pdfium" the
//! report counts, per renderer, the pages where it is the *outlier*: the
//! other two agree (SSIM ≥ `AGREE`) and it clearly disagrees with both
//! (SSIM < `DISAGREE`). A renderer
//! with fewer outlier pages and fewer failures is the more compatible one on
//! this corpus. Each document runs in a child process with a timeout so a
//! crash or hang in any renderer is recorded instead of aborting the run.

use std::{
    collections::BTreeMap,
    env, fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

type AnyError = Box<dyn std::error::Error + Send + Sync>;

/// SSIM at or above which two renders are counted as agreeing.
const AGREE: f64 = 0.92;
/// SSIM below which a render clearly disagrees with another.
const DISAGREE: f64 = 0.85;
/// Channel difference above which a pixel counts as different.
const PIXEL_THRESHOLD: u8 = 48;
/// Box blur radius applied to luma before SSIM, in pixels.
const BLUR_RADIUS: usize = 2;
const DOC_TIMEOUT: Duration = Duration::from_secs(180);
const POPPLER_TIMEOUT: Duration = Duration::from_secs(60);
const RENDERERS: [&str; 3] = ["harumi", "pdfium", "poppler"];

#[derive(Serialize, Deserialize, Default, Clone)]
struct RenderResult {
    ok: bool,
    error: Option<String>,
    ms: f64,
    warnings: Vec<String>,
    /// The raster is a single colour (nothing visible was drawn).
    blank: bool,
}

#[derive(Serialize, Deserialize, Clone)]
struct PageReport {
    page: u32,
    width: u32,
    height: u32,
    results: BTreeMap<String, RenderResult>,
    /// Pairwise SSIM, keyed "a-b" (alphabetical renderer names).
    ssim: BTreeMap<String, f64>,
    /// Pairwise share of differing pixels, same keys.
    diff_ratio: BTreeMap<String, f64>,
    /// Renderer that disagrees with the two others, which agree.
    outlier: Option<String>,
}

#[derive(Serialize, Deserialize, Clone)]
struct DocReport {
    file: String,
    page_count: Option<u32>,
    pages_compared: u32,
    /// Document-level failure (open error, crash, timeout) per renderer.
    open_errors: BTreeMap<String, String>,
    pages: Vec<PageReport>,
}

#[derive(Serialize, Default)]
struct RendererSummary {
    pages_ok: usize,
    pages_failed: usize,
    /// Blank output where at least one other renderer drew something.
    pages_blank: usize,
    outlier_pages: usize,
    total_ms: f64,
    warnings: usize,
}

#[derive(Serialize, Default)]
struct PairSummary {
    pages: usize,
    mean_ssim: f64,
    median_ssim: f64,
    pages_ssim_ge_agree: usize,
    pages_ssim_ge_0_99: usize,
    mean_diff_ratio: f64,
}

#[derive(Serialize)]
struct Report {
    tool: &'static str,
    version: u8,
    corpus_dir: String,
    scale: f32,
    max_pages_per_doc: u32,
    agree_ssim: f64,
    disagree_ssim: f64,
    pixel_threshold: u8,
    documents: usize,
    pages: usize,
    renderers: BTreeMap<&'static str, RendererSummary>,
    pairs: BTreeMap<String, PairSummary>,
    /// Pages sorted by harumi-vs-Pdfium SSIM, worst first.
    worst_harumi_vs_pdfium: Vec<(String, u32, f64)>,
    docs: Vec<DocReport>,
}

fn usage() -> ! {
    eprintln!(
        "usage: harumi-real-pdf-render-compare <corpus-dir> <output.json> \
         [--scale S] [--max-pages N] [--diff-dir DIR]"
    );
    std::process::exit(2);
}

fn main() -> Result<(), AnyError> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--one") {
        // Child: --one <pdf> <scale> <max-pages> <diff-dir|->
        let doc = one_document(
            Path::new(&args[1]),
            args[2].parse()?,
            args[3].parse()?,
            (args[4] != "-").then(|| PathBuf::from(&args[4])),
        );
        println!("{}", serde_json::to_string(&doc)?);
        return Ok(());
    }
    if args.len() < 2 {
        usage();
    }
    let corpus = PathBuf::from(&args[0]);
    let output = PathBuf::from(&args[1]);
    let mut scale = 1.5f32;
    let mut max_pages = 3u32;
    let mut diff_dir: Option<PathBuf> = None;
    let mut it = args[2..].iter();
    while let Some(flag) = it.next() {
        let value = it.next().unwrap_or_else(|| usage());
        match flag.as_str() {
            "--scale" => scale = value.parse()?,
            "--max-pages" => max_pages = value.parse()?,
            "--diff-dir" => diff_dir = Some(PathBuf::from(value)),
            _ => usage(),
        }
    }
    if let Some(dir) = &diff_dir {
        fs::create_dir_all(dir)?;
    }
    let mut paths: Vec<PathBuf> = fs::read_dir(&corpus)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")))
        .collect();
    paths.sort();

    let exe = env::current_exe()?;
    let mut docs = Vec::new();
    for (i, path) in paths.iter().enumerate() {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        eprintln!("[{}/{}] {name}", i + 1, paths.len());
        let diff = diff_dir
            .as_ref()
            .map_or("-".to_string(), |d| d.display().to_string());
        docs.push(run_child(&exe, path, &name, scale, max_pages, &diff));
    }
    let report = summarize(&corpus, scale, max_pages, docs);
    fs::write(&output, serde_json::to_string_pretty(&report)? + "\n")?;
    for (name, s) in &report.renderers {
        eprintln!(
            "{name}: ok {} failed {} blank {} outlier {} total {:.0} ms",
            s.pages_ok, s.pages_failed, s.pages_blank, s.outlier_pages, s.total_ms
        );
    }
    for (pair, s) in &report.pairs {
        eprintln!(
            "{pair}: mean SSIM {:.4}, median {:.4}, >= {AGREE} on {}/{} pages",
            s.mean_ssim, s.median_ssim, s.pages_ssim_ge_agree, s.pages
        );
    }
    Ok(())
}

fn run_child(
    exe: &Path,
    path: &Path,
    name: &str,
    scale: f32,
    max_pages: u32,
    diff: &str,
) -> DocReport {
    let failed = |why: &str| DocReport {
        file: name.to_string(),
        page_count: None,
        pages_compared: 0,
        open_errors: RENDERERS
            .iter()
            .map(|r| (r.to_string(), why.to_string()))
            .collect(),
        pages: vec![],
    };
    let why = match spawn_one(exe, path, scale, max_pages, diff, None) {
        Ok(doc) => return doc,
        Err(why) => why,
    };
    // Attribute the crash or hang: rerun without one in-process renderer.
    for culprit in ["pdfium", "harumi"] {
        if let Ok(mut doc) = spawn_one(exe, path, scale, max_pages, diff, Some(culprit)) {
            doc.open_errors.insert(culprit.into(), why.clone());
            for page in &mut doc.pages {
                if let Some(r) = page.results.get_mut(culprit) {
                    *r = RenderResult {
                        error: Some(why.clone()),
                        ..Default::default()
                    };
                }
                page.outlier = find_outlier(&page.results, &page.ssim);
            }
            return doc;
        }
    }
    failed(&why)
}

fn spawn_one(
    exe: &Path,
    path: &Path,
    scale: f32,
    max_pages: u32,
    diff: &str,
    skip: Option<&str>,
) -> Result<DocReport, String> {
    let mut cmd = Command::new(exe);
    cmd.arg("--one")
        .arg(path)
        .arg(scale.to_string())
        .arg(max_pages.to_string())
        .arg(diff)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(skip) = skip {
        cmd.env("HARUMI_COMPARE_SKIP", skip);
    }
    let mut child = cmd.spawn().map_err(|e| format!("spawn: {e}"))?;
    let mut stdout = child.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stdout.read_to_string(&mut s);
        s
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() > DOC_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => break None,
        }
    };
    let out = reader.join().unwrap_or_default();
    match status {
        None => Err("timeout".into()),
        Some(s) if !s.success() => Err(format!("crashed: {s}")),
        Some(_) => serde_json::from_str(out.trim()).map_err(|e| format!("bad child output: {e}")),
    }
}

struct Raster {
    width: u32,
    height: u32,
    rgb: Vec<u8>,
}

impl Raster {
    fn from_rgba(width: u32, height: u32, rgba: &[u8]) -> Self {
        let mut rgb = Vec::with_capacity((width * height * 3) as usize);
        for px in rgba.chunks_exact(4) {
            let a = px[3] as u32;
            for c in &px[..3] {
                // Composite straight alpha over white.
                rgb.push(((*c as u32 * a + 255 * (255 - a)) / 255) as u8);
            }
        }
        Raster { width, height, rgb }
    }

    fn is_blank(&self) -> bool {
        let first = &self.rgb[..3.min(self.rgb.len())];
        self.rgb.chunks_exact(3).all(|p| p == first)
    }
}

/// A CJK fallback font from `HARUMI_CJK_FALLBACK` (Pdfium and Poppler find
/// system fonts on their own; harumi only uses what the caller configures).
fn cjk_fallbacks() -> Option<harumi::FontFallbacks> {
    let path = env::var_os("HARUMI_CJK_FALLBACK")?;
    let data: std::sync::Arc<[u8]> = fs::read(path).ok()?.into();
    Some(
        harumi::FontFallbacks::new()
            .with(harumi::FallbackFamily::Gothic, data.clone())
            .with(harumi::FallbackFamily::Mincho, data),
    )
}

fn one_document(path: &Path, scale: f32, max_pages: u32, diff_dir: Option<PathBuf>) -> DocReport {
    let name = path.file_name().unwrap().to_string_lossy().to_string();
    let mut report = DocReport {
        file: name.clone(),
        page_count: None,
        pages_compared: 0,
        open_errors: BTreeMap::new(),
        pages: vec![],
    };
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            for r in RENDERERS {
                report.open_errors.insert(r.into(), e.to_string());
            }
            return report;
        }
    };

    let skip = env::var("HARUMI_COMPARE_SKIP").unwrap_or_default();
    let harumi_doc = if skip == "harumi" {
        Err("skipped".to_string())
    } else {
        std::panic::catch_unwind(|| harumi::Document::from_bytes(&bytes))
            .map_err(|_| "panic".to_string())
            .and_then(|r| r.map_err(|e| e.to_string()))
    };
    let harumi_doc = match harumi_doc {
        _ if skip == "harumi" => None,
        Ok(d) => Some(d),
        Err(e) => {
            report.open_errors.insert("harumi".into(), e);
            None
        }
    };

    let bindings = match env::var("PDFIUM_LIBRARY_PATH") {
        _ if skip == "pdfium" => Err(pdfium_render::prelude::PdfiumError::PdfiumLibraryBindingsAlreadyInitialized),
        Ok(p) => pdfium_render::prelude::Pdfium::bind_to_library(p),
        Err(_) => pdfium_render::prelude::Pdfium::bind_to_system_library(),
    };
    let pdfium = match bindings {
        Ok(b) => Some(pdfium_render::prelude::Pdfium::new(b)),
        Err(e) => {
            report.open_errors.insert("pdfium".into(), format!("bind: {e}"));
            None
        }
    };
    let pdfium_doc = pdfium.as_ref().and_then(|p| {
        match p.load_pdf_from_byte_slice(&bytes, None) {
            Ok(d) => Some(d),
            Err(e) => {
                report.open_errors.insert("pdfium".into(), e.to_string());
                None
            }
        }
    });

    let page_count = harumi_doc
        .as_ref()
        .map(|d| d.page_count())
        .or_else(|| pdfium_doc.as_ref().map(|d| d.pages().len() as u32));
    report.page_count = page_count;
    let Some(page_count) = page_count else {
        return report;
    };
    let pages = page_count.min(max_pages);
    report.pages_compared = pages;

    for page in 1..=pages {
        let mut results: BTreeMap<String, RenderResult> = BTreeMap::new();
        let mut rasters: BTreeMap<&str, Raster> = BTreeMap::new();

        // harumi decides the pixel size; the others render at exactly it.
        let mut size: Option<(u32, u32)> = None;
        if let Some(doc) = &harumi_doc {
            let mut opts = harumi::RenderOptions::new().with_scale(scale);
            if let Some(fonts) = cjk_fallbacks() {
                opts = opts.with_fallback_fonts(fonts);
            }
            let started = Instant::now();
            let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                doc.render_page(page, &opts)
            }));
            let ms = started.elapsed().as_secs_f64() * 1000.0;
            let mut res = RenderResult {
                ms,
                ..Default::default()
            };
            match out {
                Ok(Ok(r)) => {
                    res.ok = true;
                    res.warnings = r.warnings.iter().map(|w| w.message.clone()).collect();
                    size = Some((r.width, r.height));
                    rasters.insert("harumi", Raster::from_rgba(r.width, r.height, &r.data));
                }
                Ok(Err(e)) => res.error = Some(e.to_string()),
                Err(_) => res.error = Some("panic".into()),
            }
            results.insert("harumi".into(), res);
        } else {
            results.insert(
                "harumi".into(),
                RenderResult {
                    error: report.open_errors.get("harumi").cloned(),
                    ..Default::default()
                },
            );
        }

        if let Some(doc) = &pdfium_doc {
            let mut res = RenderResult::default();
            let started = Instant::now();
            let out = (|| -> Result<Raster, String> {
                let p = doc
                    .pages()
                    .get((page - 1) as i32)
                    .map_err(|e| e.to_string())?;
                let (w, h) = size.unwrap_or_else(|| {
                    (
                        (p.width().value * scale).round().max(1.0) as u32,
                        (p.height().value * scale).round().max(1.0) as u32,
                    )
                });
                if size.is_none() {
                    size = Some((w, h));
                }
                let cfg = pdfium_render::prelude::PdfRenderConfig::new()
                    .set_fixed_size(w as i32, h as i32)
                    .render_form_data(true)
                    .render_annotations(true);
                let bmp = p.render_with_config(&cfg).map_err(|e| e.to_string())?;
                Ok(Raster::from_rgba(
                    bmp.width() as u32,
                    bmp.height() as u32,
                    &bmp.as_rgba_bytes(),
                ))
            })();
            res.ms = started.elapsed().as_secs_f64() * 1000.0;
            match out {
                Ok(r) => {
                    res.ok = true;
                    rasters.insert("pdfium", r);
                }
                Err(e) => res.error = Some(e),
            }
            results.insert("pdfium".into(), res);
        } else {
            results.insert(
                "pdfium".into(),
                RenderResult {
                    error: report.open_errors.get("pdfium").cloned(),
                    ..Default::default()
                },
            );
        }

        let Some((w, h)) = size else {
            results.insert(
                "poppler".into(),
                RenderResult {
                    error: Some("no page size".into()),
                    ..Default::default()
                },
            );
            report.pages.push(PageReport {
                page,
                width: 0,
                height: 0,
                results,
                ssim: BTreeMap::new(),
                diff_ratio: BTreeMap::new(),
                outlier: None,
            });
            continue;
        };

        let started = Instant::now();
        let mut res = RenderResult::default();
        match poppler(path, page, w, h) {
            Ok(r) => {
                res.ok = true;
                rasters.insert("poppler", r);
            }
            Err(e) => res.error = Some(e),
        }
        res.ms = started.elapsed().as_secs_f64() * 1000.0;
        results.insert("poppler".into(), res);

        for (name, r) in &rasters {
            results.get_mut(*name).unwrap().blank = r.is_blank();
        }

        let mut ssim_map = BTreeMap::new();
        let mut diff_map = BTreeMap::new();
        let names: Vec<&str> = rasters.keys().copied().collect();
        for i in 0..names.len() {
            for j in i + 1..names.len() {
                let (a, b) = (&rasters[names[i]], &rasters[names[j]]);
                let key = format!("{}-{}", names[i], names[j]);
                let (s, d) = compare(a, b);
                ssim_map.insert(key.clone(), s);
                diff_map.insert(key, d);
            }
        }
        let outlier = find_outlier(&results, &ssim_map);

        if let Some(dir) = &diff_dir {
            let hp = ssim_map.get("harumi-pdfium").copied().unwrap_or(0.0);
            if hp < AGREE || outlier.is_some() {
                let stem = name.trim_end_matches(".pdf");
                let _ = write_strip(&dir.join(format!("{stem}-p{page}.png")), &rasters);
            }
        }

        report.pages.push(PageReport {
            page,
            width: w,
            height: h,
            results,
            ssim: ssim_map,
            diff_ratio: diff_map,
            outlier,
        });
    }
    report
}

/// The renderer whose output disagrees with both others while the others
/// agree; a failed or missing render counts as disagreeing.
fn find_outlier(
    results: &BTreeMap<String, RenderResult>,
    ssim: &BTreeMap<String, f64>,
) -> Option<String> {
    let pair = |a: &str, b: &str| {
        let key = if a < b {
            format!("{a}-{b}")
        } else {
            format!("{b}-{a}")
        };
        ssim.get(&key).copied().unwrap_or(0.0)
    };
    for r in RENDERERS {
        let others: Vec<&str> = RENDERERS.iter().copied().filter(|o| *o != r).collect();
        let others_ok = others.iter().all(|o| results.get(*o).is_some_and(|x| x.ok));
        if !others_ok || pair(others[0], others[1]) < AGREE {
            continue;
        }
        let ok = results.get(r).is_some_and(|x| x.ok);
        if !ok || (pair(r, others[0]) < DISAGREE && pair(r, others[1]) < DISAGREE) {
            return Some(r.to_string());
        }
    }
    None
}

fn poppler(path: &Path, page: u32, w: u32, h: u32) -> Result<Raster, String> {
    let dir = env::temp_dir().join(format!("harumi-render-compare-{}", std::process::id()));
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let base = dir.join("p");
    let mut child = Command::new("pdftoppm")
        .args(["-png", "-singlefile", "-f", &page.to_string(), "-l", &page.to_string()])
        .args(["-scale-to-x", &w.to_string(), "-scale-to-y", &h.to_string()])
        .arg(path)
        .arg(&base)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("pdftoppm: {e}"))?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() > POPPLER_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("timeout".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => return Err(e.to_string()),
        }
    }
    let file = base.with_extension("png");
    let r = read_png(&file);
    let _ = fs::remove_file(&file);
    r
}

fn read_png(path: &Path) -> Result<Raster, String> {
    let file = fs::File::open(path).map_err(|e| format!("no output: {e}"))?;
    let mut decoder = png::Decoder::new(file);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let (w, h) = (info.width, info.height);
    let data = &buf[..info.buffer_size()];
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => data.to_vec(),
        png::ColorType::Rgb => data
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::Grayscale => data.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::GrayscaleAlpha => data
            .chunks_exact(2)
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        other => return Err(format!("unsupported PNG colour type {other:?}")),
    };
    Ok(Raster::from_rgba(w, h, &rgba))
}

/// (SSIM over luma in 8×8 blocks that hold content in either raster, share of pixels differing by more than
/// `PIXEL_THRESHOLD` in some channel), over the common area.
fn compare(a: &Raster, b: &Raster) -> (f64, f64) {
    let w = a.width.min(b.width) as usize;
    let h = a.height.min(b.height) as usize;
    if w == 0 || h == 0 {
        return (0.0, 1.0);
    }
    // Luma blurred with a box filter, so sub-pixel anti-aliasing and glyph
    // hinting differences (which every pair of renderers has) do not
    // dominate the score; missing or misplaced marks still do.
    let blurred = |r: &Raster| -> Vec<f64> {
        let mut l = vec![0.0; w * h];
        for y in 0..h {
            for x in 0..w {
                let i = (y * r.width as usize + x) * 3;
                l[y * w + x] = 0.299 * r.rgb[i] as f64
                    + 0.587 * r.rgb[i + 1] as f64
                    + 0.114 * r.rgb[i + 2] as f64;
            }
        }
        box_blur(&l, w, h, BLUR_RADIUS)
    };
    let (la_img, lb_img) = (blurred(a), blurred(b));
    let luma = |img: &Vec<f64>, x: usize, y: usize| img[y * w + x];
    let mut differing = 0usize;
    for y in 0..h {
        for x in 0..w {
            let ia = (y * a.width as usize + x) * 3;
            let ib = (y * b.width as usize + x) * 3;
            if (0..3).any(|c| a.rgb[ia + c].abs_diff(b.rgb[ib + c]) > PIXEL_THRESHOLD) {
                differing += 1;
            }
        }
    }
    const C1: f64 = (0.01 * 255.0) * (0.01 * 255.0);
    const C2: f64 = (0.03 * 255.0) * (0.03 * 255.0);
    let (mut total, mut blocks) = (0.0, 0usize);
    let step = 8;
    let mut by = 0;
    while by < h {
        let mut bx = 0;
        while bx < w {
            let (x1, y1) = ((bx + step).min(w), (by + step).min(h));
            let n = ((x1 - bx) * (y1 - by)) as f64;
            let (mut sa, mut sb, mut saa, mut sbb, mut sab) = (0.0, 0.0, 0.0, 0.0, 0.0);
            for y in by..y1 {
                for x in bx..x1 {
                    let (la, lb) = (luma(&la_img, x, y), luma(&lb_img, x, y));
                    sa += la;
                    sb += lb;
                    saa += la * la;
                    sbb += lb * lb;
                    sab += la * lb;
                }
            }
            let (ma, mb) = (sa / n, sb / n);
            let va = (saa / n - ma * ma).max(0.0);
            let vb = (sbb / n - mb * mb).max(0.0);
            let cov = sab / n - ma * mb;
            // Only blocks with content in either raster count, so a page
            // that is mostly blank paper cannot score well while missing
            // its few marks.
            let content = va > 4.0 || vb > 4.0 || ma < 250.0 || mb < 250.0;
            if content {
                total += ((2.0 * ma * mb + C1) * (2.0 * cov + C2))
                    / ((ma * ma + mb * mb + C1) * (va + vb + C2));
                blocks += 1;
            }
            bx += step;
        }
        by += step;
    }
    let ssim = if blocks == 0 { 1.0 } else { total / blocks as f64 };
    (ssim, differing as f64 / (w * h) as f64)
}

fn box_blur(src: &[f64], w: usize, h: usize, r: usize) -> Vec<f64> {
    let mut tmp = vec![0.0; w * h];
    for y in 0..h {
        for x in 0..w {
            let (x0, x1) = (x.saturating_sub(r), (x + r).min(w - 1));
            let row = &src[y * w + x0..=y * w + x1];
            tmp[y * w + x] = row.iter().sum::<f64>() / row.len() as f64;
        }
    }
    let mut out = vec![0.0; w * h];
    for y in 0..h {
        let (y0, y1) = (y.saturating_sub(r), (y + r).min(h - 1));
        for x in 0..w {
            let mut sum = 0.0;
            for yy in y0..=y1 {
                sum += tmp[yy * w + x];
            }
            out[y * w + x] = sum / (y1 - y0 + 1) as f64;
        }
    }
    out
}

/// harumi | Pdfium | Poppler side by side, for eyeballing the worst pages.
fn write_strip(path: &Path, rasters: &BTreeMap<&str, Raster>) -> Result<(), AnyError> {
    let order = ["harumi", "pdfium", "poppler"];
    let h = rasters.values().map(|r| r.height).max().unwrap_or(0);
    let cell = rasters.values().map(|r| r.width).max().unwrap_or(0);
    if h == 0 || cell == 0 {
        return Ok(());
    }
    let gap = 8u32;
    let width = cell * 3 + gap * 2;
    let mut rgb = vec![200u8; (width * h * 3) as usize];
    for (i, name) in order.iter().enumerate() {
        let Some(r) = rasters.get(name) else { continue };
        let x0 = i as u32 * (cell + gap);
        for y in 0..r.height {
            let src = (y * r.width * 3) as usize;
            let dst = ((y * width + x0) * 3) as usize;
            rgb[dst..dst + (r.width * 3) as usize]
                .copy_from_slice(&r.rgb[src..src + (r.width * 3) as usize]);
        }
    }
    let file = fs::File::create(path)?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), width, h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()?.write_image_data(&rgb)?;
    Ok(())
}

fn summarize(corpus: &Path, scale: f32, max_pages: u32, docs: Vec<DocReport>) -> Report {
    let mut renderers: BTreeMap<&'static str, RendererSummary> = RENDERERS
        .iter()
        .map(|r| (*r, RendererSummary::default()))
        .collect();
    let mut pair_values: BTreeMap<String, (Vec<f64>, Vec<f64>)> = BTreeMap::new();
    let mut worst = Vec::new();
    let mut pages = 0;
    for doc in &docs {
        if doc.pages.is_empty() {
            // Whole-document failure: count one failed page per renderer
            // that failed to open, so crashes are visible in the summary.
            for (r, _) in &doc.open_errors {
                if let Some(s) = renderers.get_mut(r.as_str()) {
                    s.pages_failed += doc.pages_compared.max(1) as usize;
                }
            }
            continue;
        }
        for page in &doc.pages {
            pages += 1;
            let any_drawn = page.results.values().any(|r| r.ok && !r.blank);
            for (name, res) in &page.results {
                let Some(s) = renderers.get_mut(name.as_str()) else {
                    continue;
                };
                if res.ok {
                    s.pages_ok += 1;
                    if res.blank && any_drawn {
                        s.pages_blank += 1;
                    }
                } else {
                    s.pages_failed += 1;
                }
                s.total_ms += res.ms;
                s.warnings += res.warnings.len();
            }
            if let Some(o) = &page.outlier {
                if let Some(s) = renderers.get_mut(o.as_str()) {
                    s.outlier_pages += 1;
                }
            }
            for (k, v) in &page.ssim {
                let e = pair_values.entry(k.clone()).or_default();
                e.0.push(*v);
                e.1.push(page.diff_ratio[k]);
            }
            let hp = page.ssim.get("harumi-pdfium").copied();
            let harumi_ok = page.results.get("harumi").is_some_and(|r| r.ok);
            worst.push((doc.file.clone(), page.page, if harumi_ok { hp.unwrap_or(0.0) } else { 0.0 }));
        }
    }
    let pairs = pair_values
        .into_iter()
        .map(|(k, (mut s, d))| {
            let n = s.len();
            let mean = s.iter().sum::<f64>() / n as f64;
            s.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let summary = PairSummary {
                pages: n,
                mean_ssim: mean,
                median_ssim: s[n / 2],
                pages_ssim_ge_agree: s.iter().filter(|v| **v >= AGREE).count(),
                pages_ssim_ge_0_99: s.iter().filter(|v| **v >= 0.99).count(),
                mean_diff_ratio: d.iter().sum::<f64>() / n as f64,
            };
            (k, summary)
        })
        .collect();
    worst.sort_by(|a, b| a.2.partial_cmp(&b.2).unwrap());
    worst.truncate(60);
    Report {
        tool: "real-pdf-render-compare",
        version: 1,
        corpus_dir: corpus.display().to_string(),
        scale,
        max_pages_per_doc: max_pages,
        agree_ssim: AGREE,
        disagree_ssim: DISAGREE,
        pixel_threshold: PIXEL_THRESHOLD,
        documents: docs.len(),
        pages,
        renderers,
        pairs,
        worst_harumi_vs_pdfium: worst,
        docs,
    }
}
