//! Fills the forms listed in a plan with each engine's public API.
//!
//! usage: harumi-form-fill-compare <plan.json> <pdf-dir> <out-dir> [font.ttf]
//!
//! With a font, harumi fills text and choice fields with it
//! (`fill_form_with_font`).
//!
//! The plan (written by `scripts/check-form-fill-compare.py`) maps a file name
//! to `{name, kind, value}` entries. Each engine writes `<out>/<engine>/<file>`
//! and `<out>/<engine>.json` with the errors it reported.

use std::{collections::BTreeMap, env, error::Error, fs, panic, path::Path};

#[derive(serde::Deserialize)]
struct Entry {
    name: String,
    kind: String,
    value: String,
}

type Outcome = Result<(Vec<u8>, Vec<String>), Box<dyn Error + Send + Sync>>;

fn harumi(path: &Path, entries: &[Entry], font: Option<&[u8]>) -> Outcome {
    let mut doc = harumi::Document::from_file(path)?;
    let mut errors = Vec::new();
    let values: Vec<(&str, &str)> = entries
        .iter()
        .map(|e| (e.name.as_str(), e.value.as_str()))
        .collect();
    match font {
        // One call, so that the font is embedded once.
        Some(font) => {
            let handle = doc.embed_font(font)?;
            let found = doc.fill_form_with_font(&values, handle)?;
            if found < values.len() {
                errors.push(format!("{} fields not found", values.len() - found));
            }
        }
        None => {
            for (value, e) in values.iter().zip(entries) {
                match doc.fill_form(&[*value]) {
                    Ok(0) => errors.push(format!("{}: not found", e.name)),
                    Ok(_) => {}
                    Err(error) => errors.push(format!("{}: {error}", e.name)),
                }
            }
        }
    }
    Ok((doc.save_to_bytes()?, errors))
}

fn pdf_oxide(path: &Path, entries: &[Entry], _font: Option<&[u8]>) -> Outcome {
    use pdf_oxide::editor::{DocumentEditor, form_fields::FormFieldValue};
    let mut doc = DocumentEditor::open(path)?;
    let mut errors = Vec::new();
    for e in entries {
        let value = match e.kind.as_str() {
            "text" => FormFieldValue::Text(e.value.clone()),
            "checkbox" => FormFieldValue::Boolean(true),
            _ => FormFieldValue::Choice(e.value.clone()),
        };
        let mut result = doc.set_form_field_value(&e.name, value);
        if result.is_err() && e.kind == "checkbox" {
            // A checkbox with several on states takes the state's name.
            result = doc.set_form_field_value(&e.name, FormFieldValue::Choice(e.value.clone()));
        }
        if let Err(error) = result {
            errors.push(format!("{}: {error}", e.name));
        }
    }
    Ok((doc.save_to_bytes()?, errors))
}

fn main() -> Result<(), Box<dyn Error + Send + Sync>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let (plan, pdfs, out, font) = match args.as_slice() {
        [plan, pdfs, out] => (plan, pdfs, out, None),
        [plan, pdfs, out, font] => (plan, pdfs, out, Some(fs::read(font)?)),
        _ => return Err("usage: <plan.json> <pdf-dir> <out-dir> [font.ttf]".into()),
    };
    let plan: BTreeMap<String, Vec<Entry>> = serde_json::from_slice(&fs::read(plan)?)?;
    type Fill = fn(&Path, &[Entry], Option<&[u8]>) -> Outcome;
    let engines: [(&str, Fill); 2] = [("harumi", harumi), ("pdf_oxide", pdf_oxide)];
    for (engine, fill) in engines {
        let dir = Path::new(out).join(engine);
        fs::create_dir_all(&dir)?;
        let mut report = BTreeMap::new();
        for (file, entries) in &plan {
            let path = Path::new(pdfs).join(file);
            let outcome = panic::catch_unwind(|| fill(&path, entries, font.as_deref()))
                .unwrap_or_else(|_| Err("panicked".into()));
            let errors = match outcome {
                Ok((bytes, errors)) => {
                    fs::write(dir.join(file), bytes)?;
                    errors
                }
                Err(error) => vec![format!("document: {error}")],
            };
            if !errors.is_empty() {
                report.insert(file, errors);
            }
        }
        let json = serde_json::to_string_pretty(&report)?;
        fs::write(Path::new(out).join(format!("{engine}.json")), json)?;
    }
    Ok(())
}
