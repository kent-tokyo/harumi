//! Same-corpus text extraction comparison: harumi vs pdf_oxide vs unpdf.
//!
//! Every backend extracts the whole document. Text is compared with a
//! reference (Poppler `pdftotext` output, one `<name>.txt` per PDF) as a
//! multiset of non-whitespace characters, so reading order and spacing do
//! not affect the score. Timing is the median of several in-process runs.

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
                text.push_str(&doc.extract_text(page)?);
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
    eprintln!("usage: harumi-real-pdf-extract-compare <corpus-dir> <reference-dir> <output.json>");
    std::process::exit(2);
}

fn main() -> Result<(), AnyError> {
    let mut args = env::args().skip(1);
    let corpus = PathBuf::from(args.next().unwrap_or_else(|| usage()));
    let reference = PathBuf::from(args.next().unwrap_or_else(|| usage()));
    let output = PathBuf::from(args.next().unwrap_or_else(|| usage()));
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
    };
    fs::write(&output, serde_json::to_string_pretty(&report)? + "\n")?;
    Ok(())
}
