//! Text inside Form XObjects.

use super::content::{ParseCarryState, parse_content_stream};
use super::fonts::{
    FontCache, FontMap, collect_extgstates, collect_extgstates_from_resources,
    collect_fonts_from_resources_verbose, collect_fonts_verbose, collect_inherited_xobject_ids,
    collect_inherited_xobject_name_map, resolve_dict,
};
use super::matrix::{IDENTITY_CTM, multiply_ctm, read_matrix};
use super::types::{ExtractionWarning, TextFragment, WarningKind};
use lopdf::{Object, ObjectId};
use std::collections::HashMap;

/// Extract text from Form XObjects referenced in the page content.
///
/// When the page content stream contains explicit `Do` invocations (recorded in
/// `carry.do_ctm_map`), each XObject is processed with the CTM that was active at
/// its specific `Do` call.  This fixes the multi-XObject case where a single
/// accumulated CTM would be applied to all objects.
///
/// When no `Do` operators were seen (legacy / test PDFs that put content in XObjects
/// without an explicit invocation in the main stream), we fall back to processing
/// every Form XObject in the inherited /Resources dict with the current CTM.
pub(super) fn extract_text_from_xobjects(
    doc: &lopdf::Document,
    page_id: ObjectId,
    carry: &mut ParseCarryState,
    out: &mut Vec<TextFragment>,
    warnings: &mut Vec<ExtractionWarning>,
) {
    let saved_ctm = carry.ctm;
    // Save the page-level CTM stack: each XObject gets its own fresh stack starting
    // at its combined Do-time CTM × XObject matrix, independent of the page's state.
    let saved_ctm_stack = carry.ctm_stack.clone();

    if !carry.do_ctm_map.is_empty() {
        // Per-Do CTM path: process only explicitly invoked XObjects, each with its
        // own CTM captured at the time of the Do operator.
        let xobj_name_map = collect_inherited_xobject_name_map(doc, page_id);
        let do_ctm_map = std::mem::take(&mut carry.do_ctm_map);

        for (xobj_name, do_ctm) in &do_ctm_map {
            if let Some(&xobj_id) = xobj_name_map.get(xobj_name.as_slice()) {
                extract_form_text(
                    doc,
                    page_id,
                    xobj_id,
                    *do_ctm,
                    carry,
                    out,
                    warnings,
                    &mut vec![],
                    true,
                );
            }
        }

        carry.do_ctm_map = do_ctm_map;
    } else {
        // Fallback path: no Do operators observed.  Process all Form XObjects from
        // the inherited /Resources dict using the identity (or current) CTM.
        for xobj_id in collect_inherited_xobject_ids(doc, page_id) {
            extract_form_text(
                doc,
                page_id,
                xobj_id,
                saved_ctm,
                carry,
                out,
                warnings,
                &mut vec![],
                true,
            );
        }
    }

    carry.ctm = saved_ctm;
    carry.ctm_stack = saved_ctm_stack;
}

/// Text drawn by the visible annotations of a page (form field values, free
/// text and stamps), which viewers show on top of the page content.
pub(super) fn extract_annotation_text(
    doc: &lopdf::Document,
    page_id: ObjectId,
    out: &mut Vec<TextFragment>,
) {
    use crate::document::structure::{appearance_placement, normal_appearance, page_annots};

    const HIDDEN: i64 = 2;
    const NO_VIEW: i64 = 32;
    let Some(annots) = page_annots(doc, page_id) else {
        return;
    };
    let mut font_cache = FontCache::new();
    for entry in &annots {
        let Some(annot) = resolve_dict(doc, entry) else {
            continue;
        };
        let flags = annot.get(b"F").ok().and_then(|o| o.as_i64().ok());
        if flags.is_some_and(|f| f & (HIDDEN | NO_VIEW) != 0) {
            continue;
        }
        let Some(ap_id) = normal_appearance(doc, annot) else {
            continue;
        };
        let Some(ap) = doc.get_object(ap_id).ok().and_then(|o| o.as_stream().ok()) else {
            continue;
        };
        let Some(rect) = annot
            .get(b"Rect")
            .ok()
            .and_then(|o| super::page::page_box_values(doc, o))
        else {
            continue;
        };
        let Some(placement) = appearance_placement(doc, &ap.dict, &rect) else {
            continue;
        };
        let mut carry = ParseCarryState {
            font_cache: std::mem::take(&mut font_cache),
            ..ParseCarryState::default()
        };
        extract_form_text(
            doc,
            page_id,
            ap_id,
            placement,
            &mut carry,
            out,
            &mut Vec::new(),
            &mut vec![],
            false,
        );
        font_cache = carry.font_cache;
    }
}

/// How deeply Form XObjects invoking other Form XObjects are followed.
const MAX_FORM_DEPTH: usize = 8;

/// Extracts the text of one Form XObject invoked under `ctm`, then of the
/// forms it invokes. `ancestors` holds the forms being processed, to stop
/// self-referencing documents.
#[allow(clippy::too_many_arguments)]
fn extract_form_text(
    doc: &lopdf::Document,
    page_id: ObjectId,
    xobj_id: ObjectId,
    ctm: [f32; 6],
    carry: &mut ParseCarryState,
    out: &mut Vec<TextFragment>,
    warnings: &mut Vec<ExtractionWarning>,
    ancestors: &mut Vec<ObjectId>,
    // Annotation appearances only use their own resources.
    page_fonts: bool,
) {
    // Forms that invoke forms multiply: `Do` fan-out is exponential in depth.
    if carry.forms_followed >= crate::limits::MAX_FORM_INVOCATIONS {
        if carry.forms_followed == crate::limits::MAX_FORM_INVOCATIONS {
            carry.forms_followed += 1;
            warnings.push(ExtractionWarning {
                kind: WarningKind::XObjectSkipped,
                stream_id: Some((xobj_id.0, xobj_id.1)),
                message: "too many Form XObject invocations; the rest are skipped".into(),
            });
        }
        return;
    }
    carry.forms_followed += 1;
    let Some(content) = decode_form_xobject(doc, xobj_id) else {
        warnings.push(ExtractionWarning {
            kind: WarningKind::XObjectSkipped,
            stream_id: Some((xobj_id.0, xobj_id.1)),
            message: format!("Form XObject {xobj_id:?} could not be decoded"),
        });
        return;
    };
    let fonts = if page_fonts {
        xobject_fonts(doc, page_id, xobj_id, warnings, &mut carry.font_cache)
    } else {
        own_fonts(doc, xobj_id, warnings, &mut carry.font_cache)
    };
    let extgstates = xobject_extgstates(doc, page_id, xobj_id);
    carry.ctm = multiply_ctm(ctm, xobject_matrix(doc, xobj_id));
    carry.ctm_stack = vec![carry.ctm];
    // A form cannot restore a state that its page saved.
    carry.saved_states.clear();
    parse_content_stream(
        &content,
        &mut Vec::new(),
        &fonts,
        &extgstates,
        carry,
        out,
        None,
        Some(xobj_id),
    );

    let nested = std::mem::take(&mut carry.do_ctm_map);
    if nested.is_empty() || ancestors.len() >= MAX_FORM_DEPTH {
        return;
    }
    let names = form_xobject_names(doc, page_id, xobj_id);
    ancestors.push(xobj_id);
    for (name, do_ctm) in nested {
        if let Some(&child) = names.get(&name)
            && !ancestors.contains(&child)
            && is_form(doc, child)
        {
            extract_form_text(
                doc, page_id, child, do_ctm, carry, out, warnings, ancestors, page_fonts,
            );
        }
    }
    ancestors.pop();
}

fn is_form(doc: &lopdf::Document, id: ObjectId) -> bool {
    doc.get_object(id)
        .ok()
        .and_then(|o| o.as_stream().ok())
        .and_then(|s| s.dict.get(b"Subtype").ok())
        .and_then(|o| o.as_name().ok())
        == Some(b"Form")
}

/// XObject names visible inside a form: its own, then the page's.
fn form_xobject_names(
    doc: &lopdf::Document,
    page_id: ObjectId,
    xobj_id: ObjectId,
) -> HashMap<Vec<u8>, ObjectId> {
    let mut names = collect_inherited_xobject_name_map(doc, page_id);
    let own = doc
        .get_object(xobj_id)
        .ok()
        .and_then(|o| o.as_stream().ok())
        .and_then(|s| s.dict.get(b"Resources").ok())
        .and_then(|res| resolve_dict(doc, res))
        .and_then(|res| resolve_dict(doc, res.get(b"XObject").ok()?));
    if let Some(own) = own {
        for (name, value) in own.iter() {
            if let Ok(id) = value.as_reference() {
                names.insert(name.clone(), id);
            }
        }
    }
    names
}

pub(super) fn decode_form_xobject(doc: &lopdf::Document, xobj_id: ObjectId) -> Option<Vec<u8>> {
    let xobj_obj = doc.get_object(xobj_id).ok()?;
    let xobj_stream = xobj_obj.as_stream().ok()?;
    let is_form = xobj_stream.dict.get(b"Subtype").ok().and_then(|o| {
        if let Object::Name(n) = o {
            Some(n.as_slice())
        } else {
            None
        }
    }) == Some(b"Form");
    if !is_form {
        return None;
    }
    if xobj_stream.dict.get(b"Filter").is_ok() {
        if let Ok(content) = crate::limits::decompressed(xobj_stream) {
            Some(content)
        } else if !xobj_stream.content.is_empty() {
            // Fallback: lopdf may have already decoded the stream during AES-256
            // decryption, leaving final bytes in content with Filter still present.
            Some(xobj_stream.content.clone())
        } else {
            None
        }
    } else {
        Some(xobj_stream.content.clone())
    }
}

/// Resolve ExtGState resources for a Form XObject, with inherited page-level
/// entries as fallback. A private XObject entry wins on name collisions.
pub(super) fn xobject_extgstates(
    doc: &lopdf::Document,
    page_id: ObjectId,
    xobj_id: ObjectId,
) -> HashMap<Vec<u8>, f32> {
    let mut result = collect_extgstates(doc, page_id);
    let Some(resources_dict) = doc
        .get_object(xobj_id)
        .ok()
        .and_then(|object| object.as_stream().ok())
        .and_then(|stream| stream.dict.get(b"Resources").ok())
        .and_then(|resources| resolve_dict(doc, resources))
    else {
        return result;
    };
    result.extend(collect_extgstates_from_resources(doc, resources_dict));
    result
}

/// Fonts visible inside a Form XObject. Page fonts serve as a fallback for
/// XObjects that reference fonts defined on the parent page (common in
/// PScript5.dll/Distiller PDFs where the XObject has its own /Resources dict
/// but no /Font sub-entry); XObject fonts win on name collision.
pub(super) fn xobject_fonts(
    doc: &lopdf::Document,
    page_id: ObjectId,
    xobj_id: ObjectId,
    warnings: &mut Vec<ExtractionWarning>,
    cache: &mut FontCache,
) -> FontMap {
    // Page fonts are not reported here: the page pass already did.
    let page_fonts = collect_fonts_verbose(doc, page_id, &mut Vec::new(), cache);
    let xobj_specific = own_fonts(doc, xobj_id, warnings, cache);

    if xobj_specific.is_empty() {
        page_fonts
    } else {
        let mut merged = page_fonts;
        merged.extend(xobj_specific);
        merged
    }
}

/// Fonts of a Form XObject's own `/Resources`.
fn own_fonts(
    doc: &lopdf::Document,
    xobj_id: ObjectId,
    warnings: &mut Vec<ExtractionWarning>,
    cache: &mut FontCache,
) -> FontMap {
    doc.get_object(xobj_id)
        .ok()
        .and_then(|o| o.as_stream().ok())
        .and_then(|s| s.dict.get(b"Resources").ok())
        .and_then(|res_ref| resolve_dict(doc, res_ref))
        .map(|res_dict| collect_fonts_from_resources_verbose(doc, res_dict, warnings, cache))
        .unwrap_or_default()
}

pub(super) fn xobject_matrix(doc: &lopdf::Document, xobj_id: ObjectId) -> [f32; 6] {
    doc.get_object(xobj_id)
        .ok()
        .and_then(|o| o.as_stream().ok())
        .map(|s| read_matrix(&s.dict))
        .unwrap_or(IDENTITY_CTM)
}
