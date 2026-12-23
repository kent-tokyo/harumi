//! Shared steps of the `replace_text_fragments*` methods: suppressing the
//! source operators and laying out the replacement text.

use std::collections::{HashMap, HashSet};

use lopdf::{Object, ObjectId};

use super::helpers::{shrink_to_width, text_width_with_face, wrap_paragraph};
use super::types::{Color, FragmentReplaceOpts};
use crate::{extract::TextFragment, font::face::Face};

/// End offsets of the `Tj`/`TJ` operators to blank, per source stream.
#[derive(Default)]
pub(super) struct SuppressTargets {
    /// Keyed by index into the page `/Contents`.
    by_stream: HashMap<usize, HashSet<usize>>,
    /// Keyed by Form XObject id.
    by_xobject: HashMap<ObjectId, HashSet<usize>>,
}

impl SuppressTargets {
    pub(super) fn add(&mut self, fragments: &[TextFragment]) {
        for frag in fragments {
            let (Some(_), Some(op_end)) = (frag.source_op_start, frag.source_op_end) else {
                continue;
            };
            if let Some(stream) = frag.source_stream {
                self.by_stream.entry(stream).or_default().insert(op_end);
            }
            if let Some(xobject) = frag.source_xobject {
                self.by_xobject.entry(xobject).or_default().insert(op_end);
            }
        }
    }

    /// Blanks the targeted operators, rewriting each stream once, and returns
    /// their number. With `dry_run` the operators are only counted.
    pub(super) fn apply(
        &self,
        doc: &mut lopdf::Document,
        page_id: ObjectId,
        dry_run: bool,
    ) -> usize {
        let stream_ids = crate::extract::page_content_stream_ids(doc, page_id);
        let page_targets = self
            .by_stream
            .iter()
            .filter_map(|(index, ends)| Some((*stream_ids.get(*index)?, ends)));
        let xobject_targets = self.by_xobject.iter().map(|(id, ends)| (*id, ends));

        page_targets
            .chain(xobject_targets)
            .map(|(id, ends)| {
                if dry_run {
                    count_ops_in_object(doc, id, ends)
                } else {
                    suppress_ops_in_object(doc, id, ends)
                }
            })
            .sum()
    }
}

/// Replacement text laid out at the position of the fragments it replaces.
pub(super) struct Placement {
    pub(super) x: f32,
    /// `(baseline y, text)` per line.
    pub(super) lines: Vec<(f32, String)>,
    pub(super) font_size: f32,
    pub(super) color: Color,
}

impl Placement {
    /// Anchors on the first fragment with a known source; `None` if
    /// `fragments` is empty.
    pub(super) fn plan(
        font_bytes: &[u8],
        fragments: &[TextFragment],
        new_text: &str,
        opts: &FragmentReplaceOpts,
    ) -> Option<Self> {
        let anchor = fragments
            .iter()
            .find(|f| f.source_stream.is_some() || f.source_xobject.is_some())
            .or_else(|| fragments.first())?;
        let mut font_size = opts.font_size.unwrap_or(anchor.font_size).max(1.0);
        let y = anchor.y + opts.y_offset;

        // Only a width limit needs the font face, to shrink and wrap.
        let mut texts = vec![new_text.to_owned()];
        if let Some(max_width) = opts.max_width
            && let Ok(face) = Face::parse(font_bytes, 0)
        {
            if opts.shrink_to_fit {
                let min = opts.min_font_size.max(1.0);
                font_size = shrink_to_width(font_size, max_width, min, |size| {
                    text_width_with_face(new_text, &face, size)
                });
            }
            texts = wrap_paragraph(new_text, &face, font_size, max_width);
        }

        let line_height = font_size * 1.2;
        Some(Self {
            x: anchor.x,
            lines: texts
                .into_iter()
                .enumerate()
                .map(|(i, text)| (y - i as f32 * line_height, text))
                .collect(),
            font_size,
            color: opts.color.unwrap_or(Color::Rgb([0.0, 0.0, 0.0])),
        })
    }
}

/// The decompressed content of the stream `obj_id`.
fn stream_content(doc: &lopdf::Document, obj_id: ObjectId) -> Option<Vec<u8>> {
    let stream = doc.get_object(obj_id).ok()?.as_stream().ok()?;
    if stream.dict.get(b"Filter").is_ok() {
        let mut owned = stream.clone();
        crate::limits::decompress(&mut owned).ok()?;
        Some(owned.content)
    } else {
        Some(stream.content.clone())
    }
}

fn is_targeted(op: &crate::replace::Op, ends: &HashSet<usize>) -> bool {
    (op.keyword == b"Tj" || op.keyword == b"TJ") && ends.contains(&op.end)
}

/// Count how many `Tj`/`TJ` operators in an object's stream have their
/// end-offset in `ends`, without modifying the stream.
fn count_ops_in_object(doc: &lopdf::Document, obj_id: ObjectId, ends: &HashSet<usize>) -> usize {
    let Some(bytes) = stream_content(doc, obj_id) else {
        return 0;
    };
    crate::replace::parse_ops(&bytes)
        .iter()
        .filter(|op| is_targeted(op, ends))
        .count()
}

/// Suppress all `Tj`/`TJ` operators whose `parse_ops` end-offset is in `ends`
/// by replacing them with `() Tj`, and write the rebuilt bytes back. Returns
/// the number suppressed; 0 if the object cannot be found, is not a stream, or
/// cannot be decompressed.
pub(super) fn suppress_ops_in_object(
    doc: &mut lopdf::Document,
    obj_id: ObjectId,
    ends: &HashSet<usize>,
) -> usize {
    let Some(bytes) = stream_content(doc, obj_id) else {
        return 0;
    };
    let mut new_bytes: Vec<u8> = Vec::with_capacity(bytes.len() + 64);
    let mut prev_end = 0usize;
    let mut suppressed = 0usize;

    for op in &crate::replace::parse_ops(&bytes) {
        if op.start > prev_end {
            new_bytes.extend_from_slice(&bytes[prev_end..op.start]);
        }
        if is_targeted(op, ends) {
            new_bytes.extend_from_slice(b"() Tj");
            suppressed += 1;
        } else {
            new_bytes.extend_from_slice(&bytes[op.start..op.end]);
        }
        prev_end = op.end;
    }
    if prev_end < bytes.len() {
        new_bytes.extend_from_slice(&bytes[prev_end..]);
    }

    if suppressed > 0
        && let Ok(obj) = doc.get_object_mut(obj_id)
        && let Ok(stream) = obj.as_stream_mut()
    {
        stream.dict.remove(b"Filter");
        stream.dict.remove(b"DecodeParms");
        stream
            .dict
            .set("Length", Object::Integer(new_bytes.len() as i64));
        stream.content = new_bytes;
        stream.allows_compression = false;
    }
    suppressed
}
