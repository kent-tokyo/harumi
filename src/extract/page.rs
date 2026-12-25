//! Per-page extraction entry points and page geometry.

use super::content::{ParseCarryState, parse_content_stream};
use super::fonts::{
    FontCache, FontMap, collect_extgstates, collect_fonts, collect_fonts_verbose, resolve_object,
};
use super::glyphs::quad_bbox;
use super::streams::{page_content_streams, page_content_streams_verbose};
use super::types::{ExtractionWarning, TextChar, TextFragment};
use super::xobject::{extract_annotation_text, extract_text_from_xobjects};
use crate::error::Result;
use lopdf::{Object, ObjectId};

pub(crate) fn extract_text_runs_from_page(
    doc: &lopdf::Document,
    page_id: ObjectId,
) -> Result<Vec<TextFragment>> {
    let (fragments, _warnings) = extract_text_runs_from_page_verbose(doc, page_id)?;
    Ok(fragments)
}

/// The page text as a viewer shows it: content and annotation appearances,
/// without text outside the visible page or drawn twice in the same place
/// (fake bold).
pub(crate) fn extract_visible_text_from_page(
    doc: &lopdf::Document,
    page_id: ObjectId,
) -> Result<Vec<TextFragment>> {
    let geometry = page_geometry(doc, page_id);
    let (mut fragments, _warnings) = runs_from_page(doc, page_id, geometry)?;
    let mut annotations = Vec::new();
    extract_annotation_text(doc, page_id, &mut annotations);
    normalize_page_coordinates(geometry, &mut annotations);
    fragments.append(&mut annotations);

    // The MediaBox in page-local coordinates, as Poppler limits its text.
    let [mx0, my0, mx1, my1] = geometry.media_box;
    let a = transform_page_point(geometry, mx0, my0);
    let b = transform_page_point(geometry, mx1, my1);
    let (left, right) = (a.0.min(b.0), a.0.max(b.0));
    let (bottom, top) = (a.1.min(b.1), a.1.max(b.1));
    let mut seen = std::collections::HashSet::new();
    // Decide first, so the duplicate key can borrow each fragment's text.
    let keep = fragments.iter().map(|f| {
        // Only drop text clearly away from the page (another page of an
        // imposed sheet, a parked template). Along a line, fonts with missing
        // widths overshoot the edge and other readers still show the text.
        let margin = f.font_size.abs().max(1.0);
        let overshoot = right - left;
        let visible = f.x + f.width >= left - margin
            && f.x <= right + overshoot
            && f.y + f.height >= bottom - margin
            && f.y <= top + margin;
        let step = (f.font_size.abs() * 0.1).max(0.5);
        let key = (
            f.text.as_str(),
            (f.x / step).round() as i64,
            (f.y / step).round() as i64,
        );
        visible && seen.insert(key)
    });
    let keep: Vec<bool> = keep.collect();
    drop(seen);
    let mut keep = keep.into_iter();
    fragments.retain(|_| keep.next().unwrap_or(false));
    Ok(fragments)
}

/// Per-glyph boxes for one page; see [`crate::Document::extract_text_chars`].
pub(crate) fn extract_text_chars_from_page(
    doc: &lopdf::Document,
    page_id: ObjectId,
) -> Result<Vec<TextChar>> {
    let mut fragments = Vec::new();
    let mut carry = ParseCarryState {
        chars: Some(Vec::new()),
        ..ParseCarryState::default()
    };
    let streams = page_content_streams(doc, page_id);
    let fonts = collect_fonts(doc, page_id);
    parse_page(
        doc,
        page_id,
        &streams,
        &fonts,
        &mut carry,
        &mut fragments,
        &mut Vec::new(),
    );
    let mut chars = carry.chars.take().unwrap_or_default();
    let geometry = page_geometry(doc, page_id);
    for ch in &mut chars {
        let (x, y) = transform_page_point(geometry, ch.origin[0], ch.origin[1]);
        ch.origin = [x, y];
        for p in ch.quad.as_chunks_mut::<2>().0 {
            let (x, y) = transform_page_point(geometry, p[0], p[1]);
            *p = [x, y];
        }
        ch.bbox = quad_bbox(&ch.quad);
        ch.advance *= geometry.user_unit;
        ch.font_size *= geometry.user_unit;
        // transform_page_point turns the page clockwise by /Rotate.
        ch.rotation_degrees = normalize_rotation(ch.rotation_degrees - geometry.rotate as f32);
    }
    Ok(chars)
}

#[derive(Clone, Copy)]
pub(crate) struct PageGeometry {
    pub(crate) media_box: [f32; 4],
    pub(crate) crop_box: [f32; 4],
    pub(crate) user_unit: f32,
    pub(crate) rotate: i32,
}

/// Resolve the page-space geometry that viewers use for layout. Content streams
/// are authored in default user space; extraction exposes page-local points so
/// CropBox origins, physical UserUnit scaling, and page rotation do not leak
/// into layout-region inference.
pub(crate) fn page_geometry(doc: &lopdf::Document, page_id: ObjectId) -> PageGeometry {
    let mut current_id = page_id;
    let mut media_box = None;
    let mut crop_box = None;
    let mut user_unit = None;
    let mut rotate = None;

    for _ in 0..32 {
        let Ok(dict) = doc
            .get_object(current_id)
            .and_then(|object| object.as_dict())
        else {
            break;
        };
        if media_box.is_none() {
            media_box = dict
                .get(b"MediaBox")
                .ok()
                .and_then(|object| page_box_values(doc, object));
        }
        if crop_box.is_none() {
            crop_box = dict
                .get(b"CropBox")
                .ok()
                .and_then(|object| page_box_values(doc, object));
        }
        if user_unit.is_none() {
            user_unit = dict
                .get(b"UserUnit")
                .ok()
                .and_then(|object| resolve_object(doc, object))
                .and_then(object_number);
        }
        if rotate.is_none() {
            rotate = dict
                .get(b"Rotate")
                .ok()
                .and_then(|object| resolve_object(doc, object))
                .and_then(object_number)
                .map(|value| value.round() as i32);
        }
        let Some(Object::Reference(parent_id)) = dict.get(b"Parent").ok() else {
            break;
        };
        current_id = *parent_id;
    }

    let normalize = |b: [f32; 4]| {
        [
            b[0].min(b[2]),
            b[1].min(b[3]),
            b[0].max(b[2]),
            b[1].max(b[3]),
        ]
    };
    let is_empty = |b: [f32; 4]| b[2] - b[0] <= 0.0 || b[3] - b[1] <= 0.0;
    // An empty MediaBox falls back to US Letter, as Pdfium and pdf.js do.
    let media = match media_box.map(normalize) {
        Some(m) if is_empty(m) => [0.0, 0.0, 612.0, 792.0],
        Some(m) => m,
        None => [0.0, 0.0, 595.0, 842.0],
    };
    // The CropBox is clipped to the MediaBox; when they do not overlap,
    // the MediaBox is used.
    let crop = crop_box.map(normalize).map(|c| {
        let clipped = [
            c[0].max(media[0]),
            c[1].max(media[1]),
            c[2].min(media[2]),
            c[3].min(media[3]),
        ];
        if is_empty(clipped) { media } else { clipped }
    });
    PageGeometry {
        media_box: media,
        crop_box: crop.unwrap_or(media),
        user_unit: user_unit
            .filter(|value| value.is_finite() && *value > 0.0)
            .unwrap_or(1.0),
        rotate: rotate.unwrap_or(0),
    }
}

pub(super) fn page_box_values(doc: &lopdf::Document, object: &Object) -> Option<[f32; 4]> {
    let object = resolve_object(doc, object)?;
    let array = object.as_array().ok()?;
    if array.len() < 4 {
        return None;
    }
    let mut values = [0.0; 4];
    for (index, value) in values.iter_mut().enumerate() {
        *value = object_number(&array[index])?;
    }
    values
        .iter()
        .all(|value| value.is_finite())
        .then_some(values)
}

/// A glyph width (integer or real, possibly indirect), rounded to font units.
pub(super) fn width_number(doc: &lopdf::Document, object: &Object) -> Option<u32> {
    resolve_object(doc, object)
        .and_then(object_number)
        .map(|w| w.max(0.0).round() as u32)
}

pub(super) fn object_number(object: &Object) -> Option<f32> {
    match object {
        Object::Integer(value) => Some(*value as f32),
        Object::Real(value) => Some(*value as f32),
        _ => None,
    }
}

pub(super) fn normalize_page_coordinates(geometry: PageGeometry, fragments: &mut [TextFragment]) {
    for fragment in fragments {
        let (x0, y0) = transform_page_point(geometry, fragment.x, fragment.y);
        let (x1, y1) = transform_page_point(
            geometry,
            fragment.x + fragment.width,
            fragment.y + fragment.height,
        );
        fragment.x = x0.min(x1);
        fragment.y = y0.min(y1);
        fragment.width *= geometry.user_unit;
        fragment.height *= geometry.user_unit;
        if geometry.rotate.rem_euclid(360) % 180 == 90 {
            std::mem::swap(&mut fragment.width, &mut fragment.height);
        }
        fragment.rotation_degrees =
            normalize_rotation(fragment.rotation_degrees - geometry.rotate as f32);
        fragment.font_size *= geometry.user_unit;
        fragment.space_advance *= geometry.user_unit;
        fragment.tf_font_size *= geometry.user_unit;
        if let (Some(x), Some(y)) = (fragment.tm_origin_x, fragment.tm_origin_y) {
            let (x, y) = transform_page_point(geometry, x, y);
            fragment.tm_origin_x = Some(x);
            fragment.tm_origin_y = Some(y);
        }
        if let (Some(x), Some(y)) = (fragment.tm_lm_x, fragment.tm_lm_y) {
            let (x, y) = transform_page_point(geometry, x, y);
            fragment.tm_lm_x = Some(x);
            fragment.tm_lm_y = Some(y);
        }
    }
}

pub(super) fn normalize_rotation(degrees: f32) -> f32 {
    let mut normalized = degrees.rem_euclid(360.0);
    if normalized >= 360.0 - 0.0001 {
        normalized = 0.0;
    }
    normalized
}

pub(crate) fn transform_page_point(geometry: PageGeometry, x: f32, y: f32) -> (f32, f32) {
    let [x0, y0, x1, y1] = geometry.crop_box;
    let local_x = (x - x0) * geometry.user_unit;
    let local_y = (y - y0) * geometry.user_unit;
    let width = (x1 - x0) * geometry.user_unit;
    let height = (y1 - y0) * geometry.user_unit;
    match geometry.rotate.rem_euclid(360) {
        90 => (local_y, width - local_x),
        180 => (width - local_x, height - local_y),
        270 => (height - local_y, local_x),
        _ => (local_x, local_y),
    }
}

/// Like `extract_text_runs_from_page` but also collects `ExtractionWarning`s for
/// streams that could not be decompressed.
pub(crate) fn extract_text_runs_from_page_verbose(
    doc: &lopdf::Document,
    page_id: ObjectId,
) -> Result<(Vec<TextFragment>, Vec<ExtractionWarning>)> {
    runs_from_page(doc, page_id, page_geometry(doc, page_id))
}

fn runs_from_page(
    doc: &lopdf::Document,
    page_id: ObjectId,
    geometry: PageGeometry,
) -> Result<(Vec<TextFragment>, Vec<ExtractionWarning>)> {
    let (streams, mut warnings) = page_content_streams_verbose(doc, page_id);
    let mut font_cache = FontCache::new();
    let fonts = collect_fonts_verbose(doc, page_id, &mut warnings, &mut font_cache);
    let mut fragments = Vec::new();
    let mut carry = ParseCarryState {
        font_cache,
        ..ParseCarryState::default()
    };
    parse_page(
        doc,
        page_id,
        &streams,
        &fonts,
        &mut carry,
        &mut fragments,
        &mut warnings,
    );
    normalize_page_coordinates(geometry, &mut fragments);
    Ok((fragments, warnings))
}

/// Runs the page content streams, then its Form XObjects (headers, footers,
/// watermarks), through the text state machine. `carry` keeps the graphics
/// state (colour, render mode) across streams.
fn parse_page(
    doc: &lopdf::Document,
    page_id: ObjectId,
    streams: &[Vec<u8>],
    fonts: &FontMap,
    carry: &mut ParseCarryState,
    fragments: &mut Vec<TextFragment>,
    warnings: &mut Vec<ExtractionWarning>,
) {
    let extgstates = collect_extgstates(doc, page_id);
    let mut operands = Vec::new();
    for (stream_idx, stream_bytes) in streams.iter().enumerate() {
        parse_content_stream(
            stream_bytes,
            &mut operands,
            fonts,
            &extgstates,
            carry,
            fragments,
            Some(stream_idx),
            None,
        );
    }
    extract_text_from_xobjects(doc, page_id, carry, fragments, warnings);
}
