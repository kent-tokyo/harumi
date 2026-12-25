//! The AcroForm field tree: fields, their widgets and inherited attributes.

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Object, ObjectId};

use super::helpers::{acroform_dict, lopdf_string_to_rust};
use super::types::FieldType;

const MAX_FIELD_DEPTH: usize = 64;
/// Longest `/T` read and longest fully qualified name kept, in bytes. Every
/// descendant and widget repeats a name, so a huge one would be copied many
/// times over.
pub(super) const MAX_NAME: usize = 4096;

/// Field flag: radio button (`/Ff` bit 16).
pub(super) const FF_RADIO: i64 = 1 << 15;
/// Field flag: push button (`/Ff` bit 17).
pub(super) const FF_PUSH: i64 = 1 << 16;

/// A terminal field and the widget annotations that show it.
pub(super) struct Field {
    /// The dictionary that holds the field's `/V`.
    pub(super) id: ObjectId,
    /// Fully qualified name (`parent.child`).
    pub(super) name: String,
    pub(super) kind: FieldType,
    pub(super) flags: i64,
    /// Widget annotations; the field itself when both are one dictionary.
    pub(super) widgets: Vec<ObjectId>,
}

pub(super) fn dict(doc: &lopdf::Document, id: ObjectId) -> Option<&Dictionary> {
    doc.get_object(id).ok()?.as_dict().ok()
}

/// Follows a reference, if `obj` is one.
pub(super) fn resolve<'a>(doc: &'a lopdf::Document, obj: &'a Object) -> Option<&'a Object> {
    match obj {
        Object::Reference(id) => doc.get_object(*id).ok(),
        other => Some(other),
    }
}

/// The value of `key` on `d` or the closest `/Parent` that has it.
pub(super) fn inherited<'a>(
    doc: &'a lopdf::Document,
    mut d: &'a Dictionary,
    key: &[u8],
) -> Option<&'a Object> {
    for _ in 0..MAX_FIELD_DEPTH {
        if let Ok(v) = d.get(key) {
            return resolve(doc, v);
        }
        d = dict(doc, d.get(b"Parent").ok()?.as_reference().ok()?)?;
    }
    None
}

fn array<'a>(doc: &'a lopdf::Document, obj: &'a Object) -> Option<&'a Vec<Object>> {
    resolve(doc, obj)?.as_array().ok()
}

fn partial_name(doc: &lopdf::Document, d: &Dictionary) -> String {
    d.get(b"T")
        .ok()
        .and_then(|o| resolve(doc, o))
        .filter(|o| o.as_str().is_ok_and(|s| s.len() <= MAX_NAME))
        .and_then(lopdf_string_to_rust)
        .unwrap_or_default()
}

fn join_name(parent: &str, partial: &str) -> String {
    match (parent.is_empty(), partial.is_empty()) {
        (true, _) => partial.to_owned(),
        (_, true) => parent.to_owned(),
        _ => format!("{parent}.{partial}"),
    }
}

fn new_field(doc: &lopdf::Document, id: ObjectId, name: String, widgets: Vec<ObjectId>) -> Field {
    // A button's kind may sit on the widgets of a field that has none.
    let probe = dict(doc, id);
    let attr = |key: &[u8]| {
        probe
            .and_then(|d| inherited(doc, d, key))
            .or_else(|| dict(doc, *widgets.first()?).and_then(|d| inherited(doc, d, key)))
    };
    let flags = attr(b"Ff").and_then(|o| o.as_i64().ok()).unwrap_or(0);
    let kind = match attr(b"FT").and_then(|o| o.as_name().ok()) {
        Some(b"Tx") => FieldType::Text,
        Some(b"Btn") if flags & FF_RADIO != 0 => FieldType::Radio,
        Some(b"Btn") => FieldType::Checkbox,
        Some(b"Ch") => FieldType::Choice,
        Some(b"Sig") => FieldType::Signature,
        _ => FieldType::Unknown,
    };
    Field {
        id,
        name,
        kind,
        flags,
        widgets,
    }
}

fn walk(
    doc: &lopdf::Document,
    refs: &[Object],
    parent: &str,
    out: &mut Vec<Field>,
    seen: &mut HashSet<ObjectId>,
    depth: usize,
) {
    for obj in refs {
        let Object::Reference(id) = *obj else {
            continue;
        };
        // Visit each field once: hostile `/Kids` can loop or fan out.
        if depth > MAX_FIELD_DEPTH || !seen.insert(id) {
            continue;
        }
        let Some(d) = dict(doc, id) else {
            continue;
        };
        let name = join_name(parent, &partial_name(doc, d));
        // Over-long names are dropped with everything below them.
        if name.len() > MAX_NAME {
            continue;
        }
        let kids = d.get(b"Kids").ok().and_then(|o| array(doc, o));
        let widgets = match kids {
            // Kids with a name of their own are sub-fields; kids without one
            // are the widgets of this field.
            Some(kids)
                if kids.iter().any(|k| {
                    k.as_reference()
                        .ok()
                        .and_then(|k| dict(doc, k))
                        .is_some_and(|k| k.has(b"T") || k.has(b"Kids"))
                }) =>
            {
                walk(doc, kids, &name, out, seen, depth + 1);
                continue;
            }
            Some(kids) => kids
                .iter()
                .filter_map(|k| k.as_reference().ok())
                .filter(|k| seen.insert(*k))
                .collect(),
            None => vec![id],
        };
        if !name.is_empty() && name.len() <= MAX_NAME {
            out.push(new_field(doc, id, name, widgets));
        }
    }
}

/// Adds widgets that sit on a page but are missing from `/Fields`.
fn add_unlisted(doc: &lopdf::Document, out: &mut Vec<Field>, seen: &mut HashSet<ObjectId>) {
    let mut index: HashMap<ObjectId, usize> =
        out.iter().enumerate().map(|(i, f)| (f.id, i)).collect();
    for page_id in doc.get_pages().into_values() {
        let Some(annots) = dict(doc, page_id)
            .and_then(|p| p.get(b"Annots").ok())
            .and_then(|o| array(doc, o))
        else {
            continue;
        };
        for annot in annots {
            let Ok(id) = annot.as_reference() else {
                continue;
            };
            let Some(d) = dict(doc, id) else {
                continue;
            };
            if !matches!(d.get(b"Subtype").and_then(Object::as_name), Ok(b"Widget"))
                || !seen.insert(id)
            {
                continue;
            }
            // A widget without `/T` belongs to its parent field.
            let field_id = match d.get(b"Parent").and_then(Object::as_reference) {
                Ok(parent) if !d.has(b"T") => parent,
                _ => id,
            };
            if let Some(&i) = index.get(&field_id) {
                out[i].widgets.push(id);
                continue;
            }
            let mut parts = Vec::new();
            let mut node = dict(doc, field_id);
            let mut length = 0;
            while let Some(n) = node
                && parts.len() <= MAX_FIELD_DEPTH
                && length <= MAX_NAME
            {
                let part = partial_name(doc, n);
                length += part.len();
                parts.push(part);
                node = n
                    .get(b"Parent")
                    .and_then(Object::as_reference)
                    .ok()
                    .and_then(|p| dict(doc, p));
            }
            if length > MAX_NAME {
                continue;
            }
            let name = parts
                .iter()
                .rev()
                .fold(String::new(), |acc, p| join_name(&acc, p));
            if !name.is_empty() {
                index.insert(field_id, out.len());
                out.push(new_field(doc, field_id, name, vec![id]));
            }
        }
    }
}

/// All terminal fields: the `/AcroForm` tree, then page widgets the tree
/// misses (or all of them when the document has no `/AcroForm`).
pub(super) fn fields(doc: &lopdf::Document) -> Vec<Field> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    if let Some(refs) = acroform_dict(doc)
        .and_then(|form| form.get(b"Fields").ok())
        .and_then(|o| array(doc, o))
    {
        walk(doc, refs, "", &mut out, &mut seen, 0);
    }
    add_unlisted(doc, &mut out, &mut seen);
    out
}

/// The topmost `/Parent` of `id`.
pub(super) fn root(doc: &lopdf::Document, mut id: ObjectId) -> ObjectId {
    for _ in 0..MAX_FIELD_DEPTH {
        match dict(doc, id).and_then(|d| d.get(b"Parent").and_then(Object::as_reference).ok()) {
            Some(parent) if dict(doc, parent).is_some() => id = parent,
            _ => break,
        }
    }
    id
}
