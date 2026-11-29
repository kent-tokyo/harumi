//! Same-corpus text extraction comparison: harumi vs pdf_oxide vs unpdf.
//!
//! Every backend extracts the whole document. Text is compared with a
//! reference (Poppler `pdftotext` output, one `<name>.txt` per PDF) as a
//! multiset of non-whitespace characters, so reading order and spacing do
//! not affect the score. Timing is the median of several in-process runs.
//!
//! With a truth file (expected plain text per page,
//! `docs/fixtures/real-pdf-extract-truth.json`) each backend's page text is
//! also scored for reading order (edit distance over non-whitespace
//! characters), word spacing (F1 over whitespace-separated words) and line
//! breaks (F1 over lines).

use std::{
    collections::{BTreeMap, HashMap},
    env, fs,
    path::{Path, PathBuf},
    time::Instant,
};

use serde::Serialize;

type AnyError = Box<dyn std::error::Error + Send + Sync>;
const RUNS: usize = 5;

#[derive(Serialize)]
struct Report {
    tool: &'static str,
    version: u8,
    reference: &'static str,
    runs_per_measurement: usize,
    backends: BTreeMap<&'static str, BackendSummary>,
    documents: Vec<DocReport>,
    quality: Option<QualityReport>,
}

#[derive(serde::Deserialize)]
struct Truth {
    pages: Vec<TruthPage>,
}

#[derive(serde::Deserialize)]
struct TruthPage {
    file: String,
    page: u32,
    text: String,
}

#[derive(Serialize)]
struct QualityReport {
    truth: String,
    metrics: &'static str,
    /// Mean over truth pages, per backend.
    backends: BTreeMap<&'static str, QualitySummary>,
    pages: Vec<QualityPage>,
}

#[derive(Default, Serialize)]
struct QualitySummary {
    pages: usize,
    errors: usize,
    order: f64,
    words_f1: f64,
    lines_f1: f64,
}

#[derive(Serialize)]
struct QualityPage {
    file: String,
    page: u32,
    truth_chars: usize,
    results: BTreeMap<&'static str, QualityScore>,
}

#[derive(Serialize)]
struct QualityScore {
    error: Option<String>,
    order: f64,
    words_f1: f64,
    lines_f1: f64,
}

#[derive(Default, Serialize)]
struct BackendSummary {
    version: &'static str,
    documents: usize,
    errors: usize,
    reference_chars: usize,
    matched_chars: usize,
    extracted_chars: usize,
    char_recall: f64,
    char_precision: f64,
    reference_cjk_chars: usize,
    matched_cjk_chars: usize,
    cjk_recall: f64,
    total_median_ms: f64,
}

#[derive(Serialize)]
struct DocReport {
    file: String,
    reference_chars: usize,
    reference_cjk_chars: usize,
    results: BTreeMap<&'static str, BackendResult>,
}

#[derive(Serialize)]
struct BackendResult {
    error: Option<String>,
    extracted_chars: usize,
    matched_chars: usize,
    matched_cjk_chars: usize,
    median_ms: f64,
    /// First characters of the extracted text (whitespace collapsed), so
    /// documents the reference cannot read can still be compared by eye.
    preview: String,
}

const BACKENDS: [(&str, &str); 3] = [
    ("harumi", "workspace"),
    ("pdf_oxide", "0.3.78"),
    ("unpdf", "0.55.1"),
];

fn extract(backend: &str, path: &Path) -> Result<String, AnyError> {
    match backend {
        "harumi" => {
            let doc = harumi::Document::from_file(path)?;
            let mut text = String::new();
            for page in 1..=doc.page_count() {
                text.push_str(&doc.extract_text_ordered(page)?);
                text.push('\n');
            }
            Ok(text)
        }
        "pdf_oxide" => {
            let doc = pdf_oxide::PdfDocument::open(path)?;
            let mut text = String::new();
            for page in 0..doc.page_count()? {
                text.push_str(&doc.extract_text(page)?);
                text.push('\n');
            }
            Ok(text)
        }
        "unpdf" => {
            let result = unpdf::Unpdf::new().sequential().parse(path)?;
            Ok(result.plain_text())
        }
        _ => unreachable!(),
    }
}

/// Text of one page (1-based).
fn extract_page(backend: &str, path: &Path, page: u32) -> Result<String, AnyError> {
    match backend {
        "harumi" => Ok(harumi::Document::from_file(path)?.extract_text_ordered(page)?),
        "pdf_oxide" => {
            let doc = pdf_oxide::PdfDocument::open(path)?;
            Ok(doc.extract_text((page - 1) as usize)?)
        }
        "unpdf" => {
            let result = unpdf::Unpdf::new().sequential().parse(path)?;
            Ok(result
                .document
                .pages
                .iter()
                .find(|p| p.number == page)
                .map(|p| p.plain_text())
                .unwrap_or_default())
        }
        _ => unreachable!(),
    }
}

/// Bidi controls carry no text; drop them before scoring.
fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(*c as u32, 0x200E | 0x200F | 0x202A..=0x202E | 0x2066..=0x2069))
        .collect()
}

/// `1 - edit distance / longer length` over non-whitespace characters.
fn order_score(truth: &str, got: &str) -> f64 {
    let a: Vec<char> = truth.chars().filter(|c| !c.is_whitespace()).collect();
    let b: Vec<char> = got.chars().filter(|c| !c.is_whitespace()).collect();
    let n = a.len().max(b.len());
    if n == 0 {
        return 1.0;
    }
    let mut prev: Vec<u32> = (0..=b.len() as u32).collect();
    let mut cur = vec![0u32; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i as u32 + 1;
        for (j, cb) in b.iter().enumerate() {
            let sub = prev[j] + u32::from(ca != cb);
            cur[j + 1] = sub.min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    1.0 - prev[b.len()] as f64 / n as f64
}

/// F1 of two multisets of tokens.
fn multiset_f1<'a>(
    truth: impl Iterator<Item = &'a str>,
    got: impl Iterator<Item = &'a str>,
) -> f64 {
    let mut want: HashMap<&str, usize> = HashMap::new();
    let mut total_truth = 0usize;
    for t in truth {
        *want.entry(t).or_default() += 1;
        total_truth += 1;
    }
    let (mut hit, mut total_got) = (0usize, 0usize);
    for t in got {
        total_got += 1;
        if let Some(n) = want.get_mut(t)
            && *n > 0
        {
            *n -= 1;
            hit += 1;
        }
    }
    if total_truth == 0 && total_got == 0 {
        return 1.0;
    }
    if hit == 0 {
        return 0.0;
    }
    let (p, r) = (
        hit as f64 / total_got as f64,
        hit as f64 / total_truth as f64,
    );
    2.0 * p * r / (p + r)
}

/// Join words hyphenated across a line break ("com-\npile" -> "compile"),
/// as Poppler's reference text does, so line-end hyphenation is not scored.
fn dehyphenate(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = String::with_capacity(text.len());
    for (i, line) in lines.iter().enumerate() {
        let line = line.trim_end();
        let next = lines.get(i + 1).map(|l| l.trim_start());
        let joins = line.len() > 1
            && line.ends_with('-')
            && line[..line.len() - 1]
                .chars()
                .next_back()
                .is_some_and(char::is_alphabetic)
            && next
                .and_then(|n| n.chars().next())
                .is_some_and(char::is_lowercase);
        if joins {
            out.push_str(&line[..line.len() - 1]);
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn score(truth: &str, got: &str) -> QualityScore {
    let (truth, got) = (dehyphenate(&clean(truth)), dehyphenate(&clean(got)));
    let lines = |s: &'_ str| -> Vec<String> {
        s.lines()
            .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|l| !l.is_empty())
            .collect()
    };
    let (tl, gl) = (lines(&truth), lines(&got));
    QualityScore {
        error: None,
        order: order_score(&truth, &got),
        words_f1: multiset_f1(truth.split_whitespace(), got.split_whitespace()),
        lines_f1: multiset_f1(tl.iter().map(String::as_str), gl.iter().map(String::as_str)),
    }
}

fn quality(corpus: &Path, truth_path: &Path) -> Result<QualityReport, AnyError> {
    let truth: Truth = serde_json::from_str(&fs::read_to_string(truth_path)?)?;
    let mut backends: BTreeMap<&'static str, QualitySummary> = BTreeMap::new();
    let mut pages = Vec::new();
    for tp in &truth.pages {
        let path = corpus.join(&tp.file);
        let mut results = BTreeMap::new();
        for (name, _) in BACKENDS {
            eprintln!("quality: {name} {} p{}", tp.file, tp.page);
            let outcome = std::panic::catch_unwind(|| extract_page(name, &path, tp.page))
                .unwrap_or_else(|_| Err("panic".into()));
            let summary = backends.entry(name).or_default();
            summary.pages += 1;
            let s = match outcome {
                Ok(text) => score(&tp.text, &text),
                Err(e) => {
                    summary.errors += 1;
                    QualityScore {
                        error: Some(e.to_string()),
                        order: 0.0,
                        words_f1: 0.0,
                        lines_f1: 0.0,
                    }
                }
            };
            summary.order += s.order;
            summary.words_f1 += s.words_f1;
            summary.lines_f1 += s.lines_f1;
            results.insert(name, s);
        }
        pages.push(QualityPage {
            file: tp.file.clone(),
            page: tp.page,
            truth_chars: tp.text.chars().filter(|c| !c.is_whitespace()).count(),
            results,
        });
    }
    for s in backends.values_mut() {
        let n = s.pages.max(1) as f64;
        s.order /= n;
        s.words_f1 /= n;
        s.lines_f1 /= n;
    }
    Ok(QualityReport {
        truth: truth_path.display().to_string(),
        metrics: "both sides cleaned of bidi controls and line-end hyphenation; \
                  order = 1 - edit distance / length over non-whitespace chars; \
                  words_f1 / lines_f1 = F1 over whitespace-separated words / whitespace-normalized lines; \
                  each the mean over truth pages",
        backends,
        pages,
    })
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0xFF66..=0xFF9F)
}

fn histogram(text: &str) -> HashMap<char, usize> {
    let mut h = HashMap::new();
    for c in text.chars().filter(|c| !c.is_whitespace()) {
        *h.entry(c).or_default() += 1;
    }
    h
}

fn overlap(a: &HashMap<char, usize>, b: &HashMap<char, usize>, only_cjk: bool) -> usize {
    a.iter()
        .filter(|(c, _)| !only_cjk || is_cjk(**c))
        .map(|(c, n)| (*n).min(*b.get(c).unwrap_or(&0)))
        .sum()
}

fn usage() -> ! {
    eprintln!(
        "usage: harumi-real-pdf-extract-compare <corpus-dir> <reference-dir> <output.json> [truth.json]"
    );
    std::process::exit(2);
}

fn main() -> Result<(), AnyError> {
    let mut args = env::args().skip(1);
    let corpus = PathBuf::from(args.next().unwrap_or_else(|| usage()));
    let reference = PathBuf::from(args.next().unwrap_or_else(|| usage()));
    let output = PathBuf::from(args.next().unwrap_or_else(|| usage()));
    let truth = args.next().map(PathBuf::from);
    let mut paths: Vec<PathBuf> = fs::read_dir(&corpus)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")))
        .collect();
    paths.sort();

    let mut backends: BTreeMap<&'static str, BackendSummary> = BACKENDS
        .iter()
        .map(|(name, version)| {
            (
                *name,
                BackendSummary {
                    version,
                    ..Default::default()
                },
            )
        })
        .collect();
    let mut documents = Vec::new();
    for path in &paths {
        let file = path.file_name().unwrap().to_string_lossy().into_owned();
        let ref_path = reference.join(format!(
            "{}.txt",
            path.file_stem().unwrap().to_string_lossy()
        ));
        let ref_text = fs::read_to_string(&ref_path).unwrap_or_default();
        let ref_hist = histogram(&ref_text);
        let reference_chars: usize = ref_hist.values().sum();
        let reference_cjk_chars: usize = ref_hist
            .iter()
            .filter(|(c, _)| is_cjk(**c))
            .map(|(_, n)| n)
            .sum();
        let mut results = BTreeMap::new();
        for (name, _) in BACKENDS {
            eprintln!("extract: {name} {file}");
            let mut times = Vec::new();
            let mut outcome = Ok(String::new());
            for _ in 0..RUNS {
                let started = Instant::now();
                // Some backends panic on malformed input; count that as an error.
                outcome = std::panic::catch_unwind(|| extract(name, path))
                    .unwrap_or_else(|_| Err("panic".into()));
                times.push(started.elapsed().as_secs_f64() * 1000.0);
                if outcome.is_err() {
                    break;
                }
            }
            times.sort_by(|a, b| a.total_cmp(b));
            let median_ms = times[times.len() / 2];
            let summary = backends.get_mut(name).unwrap();
            summary.documents += 1;
            summary.reference_chars += reference_chars;
            summary.reference_cjk_chars += reference_cjk_chars;
            summary.total_median_ms += median_ms;
            let result = match outcome {
                Ok(text) => {
                    let hist = histogram(&text);
                    let extracted_chars: usize = hist.values().sum();
                    let matched_chars = overlap(&ref_hist, &hist, false);
                    let matched_cjk_chars = overlap(&ref_hist, &hist, true);
                    summary.extracted_chars += extracted_chars;
                    summary.matched_chars += matched_chars;
                    summary.matched_cjk_chars += matched_cjk_chars;
                    BackendResult {
                        error: None,
                        extracted_chars,
                        matched_chars,
                        matched_cjk_chars,
                        median_ms,
                        preview: text
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ")
                            .chars()
                            .take(60)
                            .collect(),
                    }
                }
                Err(e) => {
                    summary.errors += 1;
                    BackendResult {
                        error: Some(e.to_string()),
                        extracted_chars: 0,
                        matched_chars: 0,
                        matched_cjk_chars: 0,
                        median_ms,
                        preview: String::new(),
                    }
                }
            };
            results.insert(name, result);
        }
        documents.push(DocReport {
            file,
            reference_chars,
            reference_cjk_chars,
            results,
        });
    }
    let ratio = |a: usize, b: usize| if b == 0 { 0.0 } else { a as f64 / b as f64 };
    for s in backends.values_mut() {
        s.char_recall = ratio(s.matched_chars, s.reference_chars);
        s.char_precision = ratio(s.matched_chars, s.extracted_chars);
        s.cjk_recall = ratio(s.matched_cjk_chars, s.reference_cjk_chars);
    }
    let report = Report {
        tool: "real-pdf-extract-compare",
        version: 1,
        reference: "poppler pdftotext (non-whitespace character multiset)",
        runs_per_measurement: RUNS,
        backends,
        documents,
        quality: truth.map(|t| quality(&corpus, &t)).transpose()?,
    };
    fs::write(&output, serde_json::to_string_pretty(&report)? + "\n")?;
    Ok(())
}
