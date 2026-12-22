//! Bounding boxes of the images placed on a page.

use super::matrix::multiply_ctm;
use super::streams::page_content_streams;
use super::tokenizer::{Token, tokenize};
use lopdf::ObjectId;

/// Collect XObject resource names that are Image XObjects (Subtype == /Image).
pub(super) fn collect_image_xobject_names(
    doc: &lopdf::Document,
    page_id: ObjectId,
) -> Vec<Vec<u8>> {
    use lopdf::Object;
    (|| -> Option<Vec<Vec<u8>>> {
        let page_obj = doc.get_object(page_id).ok()?;
        let page_dict = page_obj.as_dict().ok()?;
        let resources_obj = page_dict.get(b"Resources").ok()?;
        let resources_dict = doc.dereference(resources_obj).ok()?.1.as_dict().ok()?;
        let xobject_obj = resources_dict.get(b"XObject").ok()?;
        let xobject_dict = doc.dereference(xobject_obj).ok()?.1.as_dict().ok()?;

        let names: Vec<Vec<u8>> = xobject_dict
            .iter()
            .filter_map(|(name, value)| {
                let xobj_id = match value {
                    Object::Reference(id) => *id,
                    _ => return None,
                };
                let xobj = doc.get_object(xobj_id).ok()?;
                let xobj_dict = xobj
                    .as_stream()
                    .ok()
                    .map(|s| &s.dict)
                    .or_else(|| xobj.as_dict().ok())?;
                let subtype = xobj_dict.get(b"Subtype").ok()?;
                if subtype == &Object::Name(b"Image".to_vec()) {
                    Some(name.to_vec())
                } else {
                    None
                }
            })
            .collect();
        Some(names)
    })()
    .unwrap_or_default()
}

/// Returns `[x, y, width, height]` in PDF points for each Image XObject on the page.
///
/// Uses the CTM at each `Do` invocation to compute placement.  Rotated and
/// sheared images are represented by the axis-aligned bounding box of their
/// transformed unit square, which is conservative for collision detection.
pub(crate) fn extract_image_bboxes_from_page(
    doc: &lopdf::Document,
    page_id: ObjectId,
) -> Vec<[f32; 4]> {
    let image_names = collect_image_xobject_names(doc, page_id);
    if image_names.is_empty() {
        return vec![];
    }

    let streams = page_content_streams(doc, page_id);
    let identity: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut ctm = identity;
    let mut ctm_stack: Vec<[f32; 6]> = Vec::new();
    let mut bboxes: Vec<[f32; 4]> = Vec::new();

    for stream_bytes in &streams {
        let tokens = tokenize(stream_bytes);
        let mut i = 0;
        while i < tokens.len() {
            if let Token::Keyword(kw) = &tokens[i].0 {
                match kw.as_slice() {
                    b"q" => {
                        ctm_stack.push(ctm);
                    }
                    b"Q" => {
                        if let Some(saved) = ctm_stack.pop() {
                            ctm = saved;
                        }
                    }
                    b"cm" if i >= 6 => {
                        // Expect 6 Number tokens immediately before `cm`.
                        let ns: Vec<f32> = tokens[i - 6..i]
                            .iter()
                            .filter_map(|(t, _)| {
                                if let Token::Number(n) = t {
                                    Some(*n)
                                } else {
                                    None
                                }
                            })
                            .collect();
                        if ns.len() == 6 {
                            ctm = multiply_ctm(ctm, [ns[0], ns[1], ns[2], ns[3], ns[4], ns[5]]);
                        }
                    }
                    b"Do" => {
                        // Operand is the Name token immediately before `Do`.
                        if i > 0
                            && let Token::Name(name) = &tokens[i - 1].0
                            && image_names.contains(name)
                            && let Some(bbox) = transformed_unit_square_bbox(ctm)
                        {
                            bboxes.push(bbox);
                        }
                    }
                    _ => {}
                }
            }
            i += 1;
        }
    }

    bboxes
}

/// Return the axis-aligned bounding box of a PDF unit square after applying a
/// six-parameter affine transform `[a b c d e f]`.
pub(super) fn transformed_unit_square_bbox(ctm: [f32; 6]) -> Option<[f32; 4]> {
    let [a, b, c, d, e, f] = ctm;
    if !ctm.iter().all(|value| value.is_finite()) {
        return None;
    }
    let points = [
        (e, f),
        (a + e, b + f),
        (c + e, d + f),
        (a + c + e, b + d + f),
    ];
    let min_x = points
        .iter()
        .map(|point| point.0)
        .fold(f32::INFINITY, f32::min);
    let max_x = points
        .iter()
        .map(|point| point.0)
        .fold(f32::NEG_INFINITY, f32::max);
    let min_y = points
        .iter()
        .map(|point| point.1)
        .fold(f32::INFINITY, f32::min);
    let max_y = points
        .iter()
        .map(|point| point.1)
        .fold(f32::NEG_INFINITY, f32::max);
    let width = max_x - min_x;
    let height = max_y - min_y;
    if width > f32::EPSILON && height > f32::EPSILON {
        Some([min_x, min_y, width, height])
    } else {
        None
    }
}
