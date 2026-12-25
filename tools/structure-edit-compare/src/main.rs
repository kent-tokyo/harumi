//! Structure-editing comparison: harumi vs lopdf vs pdf_oxide.
//!
//! Each engine applies the same page-level edits to every PDF of a corpus
//! through its public API. Every output is checked by an independent reader,
//! Poppler (`pdfinfo` / `pdftotext`): the file must open without syntax
//! errors, have the expected page count and rotation, and every page must
//! carry the same text as the source page it came from. An incremental save
//! must also keep the original bytes as its prefix.
//!
//! When the source has AcroForm fields (read by pypdf), every output that
//! keeps all pages must keep each field's name and value. When the source
//! is signed (checked by Poppler's `pdfsig`), an incremental save must keep
//! every signature valid. A page whose text cannot be read from the output
//! counts as a mismatch, never as `0/0` matched.
//!
//! usage: harumi-structure-edit-compare <corpus-dir> <output.json>

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use serde::Serialize;

mod fixtures;

const ENGINES: [&str; 3] = ["harumi", "lopdf", "pdf_oxide"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
enum Op {
    /// Load and save unchanged.
    Roundtrip,
    /// Delete the first page.
    DeleteFirst,
    /// Reverse the page order.
    Reverse,
    /// Append the document to itself.
    MergeSelf,
    /// Rotate page 1 by 90 degrees.
    Rotate,
    /// Save with every size optimization the engine offers.
    Compact,
    /// Rotate page 1 by 90 degrees and save as an incremental update.
    Incremental,
}

const OPS: [Op; 7] = [
    Op::Roundtrip,
    Op::DeleteFirst,
    Op::Reverse,
    Op::MergeSelf,
    Op::Rotate,
    Op::Compact,
    Op::Incremental,
];

#[derive(Serialize)]
struct Outcome {
    file: String,
    engine: &'static str,
    op: Op,
    /// `false` when the engine has no public API for the operation.
    supported: bool,
    error: Option<String>,
    ms: f64,
    bytes: usize,
    /// Poppler opened the output without syntax errors.
    valid: bool,
    pages_ok: bool,
    rotation_ok: bool,
    /// Pages whose text matches the source page.
    text_pages_matched: usize,
    text_pages: usize,
    /// Incremental output starts with the original bytes.
    prefix_kept: Option<bool>,
    /// Source form fields (name and value) found in the output, when the
    /// source has fields and the operation keeps every page.
    form_fields_kept: Option<(usize, usize)>,
    /// Incremental save of a signed source: every source signature that
    /// Poppler validates is still valid in the output.
    signatures_kept: Option<bool>,
    passed: bool,
}

#[derive(Serialize, Default)]
struct Summary {
    supported: usize,
    attempted: usize,
    passed: usize,
    errors: usize,
    invalid: usize,
    text_mismatch: usize,
    total_ms: f64,
    /// Median output size relative to the input.
    median_size_ratio: f64,
    /// Outputs checked for form fields / signatures, and how many kept them.
    form_checked: usize,
    form_kept: usize,
    signature_checked: usize,
    signature_kept: usize,
}

#[derive(Serialize)]
struct Report {
    tool: &'static str,
    corpus: String,
    files: usize,
    skipped_files: Vec<String>,
    /// Source files with AcroForm fields, and signed source files.
    form_files: Vec<String>,
    signed_files: Vec<String>,
    /// `false` when pypdf is not installed (form fields are not checked).
    form_check_available: bool,
    engines: BTreeMap<&'static str, String>,
    summary: BTreeMap<String, BTreeMap<String, Summary>>,
    totals: BTreeMap<&'static str, (usize, usize)>,
    /// Why supported operations failed, per engine: `error`, `invalid`
    /// (Poppler syntax errors), `pages`, `rotation`, `prefix` or `text`.
    failure_reasons: BTreeMap<&'static str, BTreeMap<String, usize>>,
    /// harumi's failed operations, with details.
    harumi_failures: Vec<Outcome>,
}

fn failure_reason(o: &Outcome) -> &'static str {
    if o.error.is_some() {
        "error"
    } else if !o.valid {
        "invalid"
    } else if !o.pages_ok {
        "pages"
    } else if !o.rotation_ok {
        "rotation"
    } else if o.prefix_kept == Some(false) {
        "prefix"
    } else if o.form_fields_kept.is_some_and(|(k, n)| k < n) {
        "form"
    } else if o.signatures_kept == Some(false) {
        "signature"
    } else if o.text_pages_matched < o.text_pages {
        "text"
    } else {
        "unknown"
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: {} <corpus-dir> <output.json>", args[0]);
        std::process::exit(2);
    }
    let corpus = PathBuf::from(&args[1]);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&corpus)
        .expect("read corpus dir")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pdf")))
        .collect();
    files.sort();
    let tmp = std::env::temp_dir().join(format!("structure-edit-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    // Forms (direct and indirect /AcroForm) and a signed file, whatever the
    // corpus holds.
    files.extend(fixtures::write(&tmp.join("fixtures")));
    let input_sizes: BTreeMap<String, u64> = files
        .iter()
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            (name, std::fs::metadata(p).map(|m| m.len()).unwrap_or(1))
        })
        .collect();
    let form_check_available = Command::new("python3")
        .args(["-c", "import pypdf"])
        .output()
        .is_ok_and(|o| o.status.success());
    if !form_check_available {
        eprintln!("warning: pypdf is not installed; form fields are not checked");
    }

    // Files are processed by a few worker threads; each file's operations
    // run one after another so timings stay comparable.
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results = std::sync::Mutex::new(Vec::new());
    let skipped = std::sync::Mutex::new(Vec::new());
    let workers = std::thread::available_parallelism()
        .map(|n| n.get().min(4))
        .unwrap_or(1);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(path) = files.get(i) else { break };
                    let name = path.file_name().unwrap().to_string_lossy().into_owned();
                    let original = std::fs::read(path).unwrap();
                    let Some(base) = poppler_baseline(path, form_check_available) else {
                        skipped.lock().unwrap().push(name);
                        continue;
                    };
                    eprintln!(
                        "[{}/{}] {name}: {} pages",
                        i + 1,
                        files.len(),
                        base.pages.len()
                    );
                    let mut local = Vec::new();
                    for op in OPS {
                        if op == Op::DeleteFirst && base.pages.len() < 2 {
                            continue;
                        }
                        for engine in ENGINES {
                            let start = Instant::now();
                            let result = run(engine, op, &original, &tmp);
                            let ms = start.elapsed().as_secs_f64() * 1000.0;
                            local
                                .push(check(&name, engine, op, &original, &base, result, ms, &tmp));
                        }
                    }
                    results.lock().unwrap().extend(local);
                }
            });
        }
    });
    let mut outcomes: Vec<Outcome> = results.into_inner().unwrap();
    outcomes.sort_by(|a, b| (&a.file, a.op, a.engine).cmp(&(&b.file, b.op, b.engine)));
    let mut skipped: Vec<String> = skipped.into_inner().unwrap();
    skipped.sort();
    let _ = std::fs::remove_dir_all(&tmp);

    let mut summary: BTreeMap<String, BTreeMap<String, Summary>> = BTreeMap::new();
    let mut totals: BTreeMap<&'static str, (usize, usize)> = BTreeMap::new();
    for engine in ENGINES {
        for op in OPS {
            let rows: Vec<&Outcome> = outcomes
                .iter()
                .filter(|o| o.engine == engine && o.op == op)
                .collect();
            let mut s = Summary::default();
            let mut ratios = Vec::new();
            for o in &rows {
                if !o.supported {
                    continue;
                }
                s.supported += 1;
                s.attempted += 1;
                s.total_ms += o.ms;
                if o.passed {
                    s.passed += 1;
                }
                if o.error.is_some() {
                    s.errors += 1;
                } else if !o.valid {
                    s.invalid += 1;
                } else if o.text_pages_matched < o.text_pages {
                    s.text_mismatch += 1;
                }
                if let Some((k, n)) = o.form_fields_kept {
                    s.form_checked += 1;
                    s.form_kept += usize::from(k == n);
                }
                if let Some(kept) = o.signatures_kept {
                    s.signature_checked += 1;
                    s.signature_kept += usize::from(kept);
                }
                if o.error.is_none() {
                    let input = input_sizes.get(&o.file).copied().unwrap_or(1) as f64;
                    ratios.push(o.bytes as f64 / input);
                }
            }
            ratios.sort_by(|a, b| a.partial_cmp(b).unwrap());
            s.median_size_ratio = ratios.get(ratios.len() / 2).copied().unwrap_or(0.0);
            let t = totals.entry(engine).or_default();
            t.0 += s.passed;
            t.1 += rows.len();
            summary
                .entry(format!("{op:?}"))
                .or_default()
                .insert(engine.to_string(), s);
        }
    }

    let files_with = |f: fn(&Outcome) -> bool| -> Vec<String> {
        let mut v: Vec<String> = outcomes
            .iter()
            .filter(|o| o.engine == "harumi" && f(o))
            .map(|o| o.file.clone())
            .collect();
        v.dedup();
        v
    };
    let form_files = files_with(|o| o.form_fields_kept.is_some());
    let signed_files = files_with(|o| o.signatures_kept.is_some());
    let report = Report {
        tool: "structure-edit-compare",
        corpus: corpus.display().to_string(),
        files: files.len(),
        skipped_files: skipped,
        form_files,
        signed_files,
        form_check_available,
        engines: BTreeMap::from([
            ("harumi", env!("CARGO_PKG_VERSION").to_string() + " (path)"),
            ("lopdf", "0.48.0".into()),
            ("pdf_oxide", "0.3.81".into()),
        ]),
        summary,
        totals,
        failure_reasons: {
            let mut m: BTreeMap<&'static str, BTreeMap<String, usize>> = BTreeMap::new();
            for o in outcomes.iter().filter(|o| o.supported && !o.passed) {
                *m.entry(o.engine)
                    .or_default()
                    .entry(format!("{:?}/{}", o.op, failure_reason(o)))
                    .or_default() += 1;
            }
            m
        },
        harumi_failures: outcomes
            .into_iter()
            .filter(|o| o.engine == "harumi" && o.supported && !o.passed)
            .collect(),
    };
    std::fs::write(&args[2], serde_json::to_string_pretty(&report).unwrap()).unwrap();
    print_table(&report);
}

fn print_table(report: &Report) {
    println!("| operation | harumi | lopdf | pdf_oxide |");
    println!("|---|---:|---:|---:|");
    for (op, engines) in &report.summary {
        let cell = |e: &str| match engines.get(e) {
            Some(s) if s.supported == 0 => "no API".to_string(),
            Some(s) => format!("{}/{}", s.passed, s.attempted),
            None => "-".into(),
        };
        println!(
            "| {op} | {} | {} | {} |",
            cell("harumi"),
            cell("lopdf"),
            cell("pdf_oxide")
        );
    }
    let total = |e: &str| {
        report
            .totals
            .get(e)
            .map(|(p, n)| format!("{p}/{n}"))
            .unwrap_or_default()
    };
    println!(
        "| **all (no API = fail)** | {} | {} | {} |",
        total("harumi"),
        total("lopdf"),
        total("pdf_oxide")
    );
    let kept = |e: &str, f: fn(&Summary) -> (usize, usize)| {
        let (k, n) = report
            .summary
            .values()
            .filter_map(|m| m.get(e))
            .map(f)
            .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
        format!("{k}/{n}")
    };
    let form = |s: &Summary| (s.form_kept, s.form_checked);
    let sig = |s: &Summary| (s.signature_kept, s.signature_checked);
    println!(
        "| form fields kept ({} files) | {} | {} | {} |",
        report.form_files.len(),
        kept("harumi", form),
        kept("lopdf", form),
        kept("pdf_oxide", form)
    );
    println!(
        "| signatures kept ({} files) | {} | {} | {} |",
        report.signed_files.len(),
        kept("harumi", sig),
        kept("lopdf", sig),
        kept("pdf_oxide", sig)
    );
    if !report.form_check_available {
        println!("\n(pypdf is not installed: form fields were not checked)");
    }
}

/// What Poppler reads from the source file.
struct Baseline {
    pages: Vec<String>,
    rotation1: i64,
    /// AcroForm terminal fields `(name, value)` (pypdf), when any.
    fields: Vec<(String, String)>,
    /// Signatures Poppler validates.
    valid_signatures: usize,
}

fn poppler_baseline(path: &Path, form_check: bool) -> Option<Baseline> {
    let info = pdfinfo(path)?;
    if info.errors {
        return None;
    }
    let pages = pdftotext_pages(path, info.pages)?;
    Some(Baseline {
        pages,
        rotation1: info.rotation1,
        fields: if form_check {
            form_fields(path).unwrap_or_default()
        } else {
            Vec::new()
        },
        valid_signatures: valid_signatures(path),
    })
}

/// Terminal AcroForm fields as `(fully qualified name, value)`, read by
/// pypdf. `None` when the file cannot be read.
fn form_fields(path: &Path) -> Option<Vec<(String, String)>> {
    const SCRIPT: &str = r#"
import json, sys, pypdf
r = pypdf.PdfReader(sys.argv[1])
fields = r.get_fields() or {}
out = []
for name, f in fields.items():
    if f.get("/Kids"):
        continue
    v = f.get("/V")
    if v is None:
        v = ""
    elif isinstance(v, dict):
        # A signature value (checked by pdfsig): its presence is enough.
        v = "<signature>"
    out.append([name, str(v)])
print(json.dumps(sorted(out)))
"#;
    let out = Command::new("timeout")
        .args(["60", "python3", "-c", SCRIPT])
        .arg(path)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    serde_json::from_slice(&out.stdout).ok()
}

/// Number of signatures Poppler's `pdfsig` reports as valid.
fn valid_signatures(path: &Path) -> usize {
    let Ok(out) = Command::new("timeout")
        .args(["60", "pdfsig", "-nocert"])
        .arg(path)
        .output()
    else {
        return 0;
    };
    String::from_utf8_lossy(&out.stdout)
        .matches("Signature is Valid")
        .count()
}

struct Info {
    pages: usize,
    rotation1: i64,
    errors: bool,
}

fn pdfinfo(path: &Path) -> Option<Info> {
    let out = Command::new("timeout")
        .args(["30", "pdfinfo", "-f", "1", "-l", "1"])
        .arg(path)
        .output()
        .ok()?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let pages = stdout
        .lines()
        .find_map(|l| l.strip_prefix("Pages:"))
        .and_then(|v| v.trim().parse().ok())?;
    let rotation1 = stdout
        .lines()
        .find(|l| l.starts_with("Page    1 rot:"))
        .and_then(|l| l.rsplit(':').next())
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0);
    let errors =
        !out.status.success() || stderr.contains("Syntax Error") || stderr.contains("Error");
    Some(Info {
        pages,
        rotation1,
        errors,
    })
}

fn pdftotext_pages(path: &Path, pages: usize) -> Option<Vec<String>> {
    let out = Command::new("timeout")
        .args(["60", "pdftotext", "-q", "-enc", "UTF-8"])
        .arg(path)
        .arg("-")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut v: Vec<String> = text
        .split('\u{c}')
        .map(|p| p.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect();
    v.truncate(pages);
    while v.len() < pages {
        v.push(String::new());
    }
    Some(v)
}

fn same_words(a: &str, b: &str) -> bool {
    let mut x: Vec<&str> = a.split_whitespace().collect();
    let mut y: Vec<&str> = b.split_whitespace().collect();
    x.sort_unstable();
    y.sort_unstable();
    x == y
}

/// Expected source page (0-based) for each output page.
fn expected_order(op: Op, n: usize) -> Vec<usize> {
    match op {
        Op::DeleteFirst => (1..n).collect(),
        Op::Reverse => (0..n).rev().collect(),
        Op::MergeSelf => (0..n).chain(0..n).collect(),
        _ => (0..n).collect(),
    }
}

#[allow(clippy::too_many_arguments)]
fn check(
    file: &str,
    engine: &'static str,
    op: Op,
    original: &[u8],
    base: &Baseline,
    result: Result<Option<Vec<u8>>, String>,
    ms: f64,
    tmp: &Path,
) -> Outcome {
    let mut o = Outcome {
        file: file.to_string(),
        engine,
        op,
        supported: true,
        error: None,
        ms,
        bytes: 0,
        valid: false,
        pages_ok: false,
        rotation_ok: false,
        text_pages_matched: 0,
        text_pages: 0,
        prefix_kept: None,
        form_fields_kept: None,
        signatures_kept: None,
        passed: false,
    };
    let bytes = match result {
        Ok(Some(b)) => b,
        Ok(None) => {
            o.supported = false;
            return o;
        }
        Err(e) => {
            o.error = Some(e.chars().take(300).collect());
            return o;
        }
    };
    o.bytes = bytes.len();
    let out_path = tmp.join(format!("{engine}-{op:?}-{file}"));
    std::fs::write(&out_path, &bytes).unwrap();
    let order = expected_order(op, base.pages.len());
    if let Some(info) = pdfinfo(&out_path) {
        o.valid = !info.errors;
        o.pages_ok = info.pages == order.len();
        let want_rot = match op {
            Op::Rotate | Op::Incremental => (base.rotation1 + 90).rem_euclid(360),
            Op::Reverse => -1,
            Op::DeleteFirst => -1,
            _ => base.rotation1,
        };
        o.rotation_ok = want_rot < 0 || info.rotation1 == want_rot;
        // Text that cannot be read from the output fails every page.
        o.text_pages = order.len();
        if o.pages_ok
            && let Some(pages) = pdftotext_pages(&out_path, info.pages)
        {
            o.text_pages_matched = order
                .iter()
                .zip(&pages)
                .enumerate()
                .filter(|(i, (src, got))| {
                    let want = &base.pages[**src];
                    // A rotated page reads in another order: compare words.
                    if *i == 0 && matches!(op, Op::Rotate | Op::Incremental) {
                        same_words(want, got)
                    } else {
                        want == *got
                    }
                })
                .count();
        }
    }
    if op == Op::Incremental {
        o.prefix_kept = Some(bytes.len() > original.len() && bytes.starts_with(original));
        if base.valid_signatures > 0 {
            o.signatures_kept = Some(valid_signatures(&out_path) >= base.valid_signatures);
        }
    }
    // Deleting page 1 may remove fields with it; every other operation keeps
    // all pages, so it must keep every field and its value.
    if !base.fields.is_empty() && op != Op::DeleteFirst {
        let got = form_fields(&out_path).unwrap_or_default();
        let kept = base.fields.iter().filter(|f| got.contains(f)).count();
        o.form_fields_kept = Some((kept, base.fields.len()));
    }
    o.passed = o.valid
        && o.pages_ok
        && o.rotation_ok
        && o.text_pages_matched == o.text_pages
        && o.text_pages > 0
        && o.prefix_kept != Some(false)
        && o.form_fields_kept.is_none_or(|(k, n)| k == n)
        && o.signatures_kept != Some(false);
    let _ = std::fs::remove_file(&out_path);
    o
}

/// Most time one operation may take before it counts as a failure.
const OP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// Runs `op` with `engine` on a worker thread (a hang counts as a
/// failure). `Ok(None)` = no public API for it.
fn run(
    engine: &'static str,
    op: Op,
    original: &[u8],
    tmp: &Path,
) -> Result<Option<Vec<u8>>, String> {
    let original = original.to_vec();
    let tmp = tmp.to_path_buf();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let r = std::panic::catch_unwind(|| match engine {
            "harumi" => run_harumi(op, &original).map(Some),
            "lopdf" => run_lopdf(op, &original),
            "pdf_oxide" => run_oxide(op, &original, &tmp),
            _ => unreachable!(),
        });
        let _ = tx.send(r.unwrap_or_else(|_| Err("panic".into())));
    });
    rx.recv_timeout(OP_TIMEOUT)
        .unwrap_or_else(|_| Err(format!("timeout after {}s", OP_TIMEOUT.as_secs())))
}

fn run_harumi(op: Op, original: &[u8]) -> Result<Vec<u8>, String> {
    use harumi::{Document, SaveOptions};
    let e = |e: harumi::Error| e.to_string();
    let mut doc = Document::from_bytes(original).map_err(e)?;
    let n = doc.page_count();
    match op {
        Op::Roundtrip => doc.save_to_bytes().map_err(e),
        Op::DeleteFirst => {
            doc.remove_page(1).map_err(e)?;
            doc.save_to_bytes().map_err(e)
        }
        Op::Reverse => {
            let order: Vec<u32> = (1..=n).rev().collect();
            doc.reorder_pages(&order).map_err(e)?;
            doc.save_to_bytes().map_err(e)
        }
        Op::MergeSelf => {
            let other = Document::from_bytes(original).map_err(e)?;
            doc.merge_from(other).map_err(e)?;
            doc.save_to_bytes().map_err(e)
        }
        Op::Rotate => {
            doc.rotate_page(1, 90).map_err(e)?;
            doc.save_to_bytes().map_err(e)
        }
        Op::Compact => doc
            .save_to_bytes_with_options(SaveOptions::compact())
            .map_err(e),
        Op::Incremental => {
            doc.rotate_page(1, 90).map_err(e)?;
            doc.save_incremental(original).map_err(e)
        }
    }
}

fn run_lopdf(op: Op, original: &[u8]) -> Result<Option<Vec<u8>>, String> {
    use lopdf::{Document, IncrementalDocument, Object};
    let e = |e: lopdf::Error| e.to_string();
    let mut doc = Document::load_mem(original).map_err(e)?;
    let rotate = |doc: &mut Document, id| -> Result<(), String> {
        let page = doc.get_dictionary_mut(id).map_err(e)?;
        let cur = page.get(b"Rotate").and_then(|o| o.as_i64()).unwrap_or(0);
        page.set("Rotate", Object::Integer((cur + 90).rem_euclid(360)));
        Ok(())
    };
    let mut out = Vec::new();
    match op {
        Op::Roundtrip => doc.save_to(&mut out).map_err(|x| x.to_string())?,
        Op::DeleteFirst => {
            doc.delete_pages(&[1]);
            doc.save_to(&mut out).map_err(|x| x.to_string())?;
        }
        // lopdf has no public API to reorder or merge page trees.
        Op::Reverse | Op::MergeSelf => return Ok(None),
        Op::Rotate => {
            let id = doc.get_pages()[&1];
            rotate(&mut doc, id)?;
            doc.save_to(&mut out).map_err(|x| x.to_string())?;
        }
        Op::Compact => {
            doc.prune_objects();
            doc.compress();
            doc.save_modern(&mut out).map_err(|x| x.to_string())?;
        }
        Op::Incremental => {
            let id = doc.get_pages()[&1];
            let mut inc = IncrementalDocument::create_from(original.to_vec(), doc);
            inc.opt_clone_object_to_new_document(id).map_err(e)?;
            rotate(&mut inc.new_document, id)?;
            inc.save_to(&mut out).map_err(|x| x.to_string())?;
        }
    }
    Ok(Some(out))
}

fn run_oxide(op: Op, original: &[u8], tmp: &Path) -> Result<Option<Vec<u8>>, String> {
    use pdf_oxide::editor::{DocumentEditor, EditableDocument, SaveOptions};
    let e = |e: pdf_oxide::Error| e.to_string();
    let mut doc = DocumentEditor::from_bytes(original.to_vec()).map_err(e)?;
    let n = doc.current_page_count();
    let plain = SaveOptions {
        incremental: false,
        compress: false,
        garbage_collect: false,
        linearize: false,
        encryption: None,
        object_streams: false,
    };
    let out = match op {
        Op::Roundtrip => doc.save_to_bytes_with_options(plain).map_err(e)?,
        Op::DeleteFirst => {
            doc.remove_page(0).map_err(e)?;
            doc.save_to_bytes_with_options(plain).map_err(e)?
        }
        Op::Reverse => {
            let order: Vec<usize> = (0..n).rev().collect();
            doc.select_pages(&order).map_err(e)?;
            doc.save_to_bytes_with_options(plain).map_err(e)?
        }
        Op::MergeSelf => {
            doc.merge_from_bytes(original).map_err(e)?;
            doc.save_to_bytes_with_options(plain).map_err(e)?
        }
        Op::Rotate => {
            doc.rotate_page_by(0, 90).map_err(e)?;
            doc.save_to_bytes_with_options(plain).map_err(e)?
        }
        Op::Compact => doc
            .save_to_bytes_with_options(SaveOptions::full_rewrite())
            .map_err(e)?,
        Op::Incremental => {
            // pdf_oxide appends incremental updates only to a file opened
            // from disk.
            let id = format!("{:?}", std::thread::current().id());
            let id: String = id.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
            let path = tmp.join(format!("oxide-inc-{id}.pdf"));
            std::fs::write(&path, original).map_err(|x| x.to_string())?;
            let mut doc = DocumentEditor::open(&path).map_err(e)?;
            doc.rotate_page_by(0, 90).map_err(e)?;
            let saved = doc.save_with_options(&path, SaveOptions::incremental());
            let bytes = std::fs::read(&path).map_err(|x| x.to_string());
            let _ = std::fs::remove_file(&path);
            saved.map_err(e)?;
            bytes?
        }
    };
    Ok(Some(out))
}
