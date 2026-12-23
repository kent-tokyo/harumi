//! The passes that rewrite existing content streams for the replacement operations.

use std::collections::HashMap;

use crate::error::{Error, Result};
use lopdf::{Dictionary, Object, ObjectId, Stream};

use super::finalize::EmbedState;
use super::helpers::{add_font_to_resources, add_font_to_xobject_resources};
use super::types::{Document, PendingOp};

/// Point the page's `/Contents` at a new stream holding `content`.
fn set_page_contents(doc: &mut lopdf::Document, page_id: ObjectId, content: Vec<u8>) -> Result<()> {
    let stream_id = doc.add_object(Object::Stream(Stream::new(Dictionary::new(), content)));
    doc.get_object_mut(page_id)?
        .as_dict_mut()?
        .set("Contents", Object::Reference(stream_id));
    Ok(())
}

/// Overwrite a Form XObject stream with uncompressed `content`.
fn replace_stream_content(doc: &mut lopdf::Document, id: ObjectId, content: Vec<u8>) {
    if let Ok(stream) = doc.get_object_mut(id).and_then(|o| o.as_stream_mut()) {
        stream.dict.remove(b"Filter");
        stream.dict.remove(b"DecodeParms");
        stream
            .dict
            .set("Length", Object::Integer(content.len() as i64));
        stream.content = content;
        stream.allows_compression = false;
    }
}

impl Document {
    /// Replace with a newly embedded font.
    pub(super) fn apply_replacements(&mut self, embedded: &HashMap<u32, EmbedState>) -> Result<()> {
        // Collect work items (cloned) to avoid borrow conflicts with self.inner.
        struct ReplaceOp {
            old_text: String,
            new_text: String,
            font_idx: u32,
            font_size_override: Option<f32>,
            char_spacing: Option<f32>,
            font_scale: Option<f32>,
            char_spacing_em: Option<f32>,
            fit: Option<crate::replace::FitParams>,
        }
        struct ReplaceWork {
            page_id: ObjectId,
            ops: Vec<ReplaceOp>,
        }
        let work: Vec<ReplaceWork> = self
            .pending
            .iter()
            .filter_map(|page| {
                let ops: Vec<_> = page
                    .ops
                    .iter()
                    .filter_map(|op| {
                        if let PendingOp::Replace(r) = op {
                            Some(ReplaceOp {
                                old_text: r.old_text.clone(),
                                new_text: r.new_text.clone(),
                                font_idx: r.font.0,
                                font_size_override: r.font_size_override,
                                char_spacing: r.char_spacing,
                                font_scale: r.font_scale,
                                char_spacing_em: r.char_spacing_em,
                                fit: r.fit,
                            })
                        } else {
                            None
                        }
                    })
                    .collect();
                if ops.is_empty() {
                    None
                } else {
                    Some(ReplaceWork {
                        page_id: page.page_id,
                        ops,
                    })
                }
            })
            .collect();

        for item in work {
            // Build resolved replacements from embedded font info.
            let mut resolved: Vec<crate::replace::ResolvedReplacement> = Vec::new();
            for op in &item.ops {
                let state = embedded
                    .get(&op.font_idx)
                    .ok_or(Error::InvalidFont(op.font_idx))?;
                resolved.push(crate::replace::ResolvedReplacement {
                    old_text: op.old_text.clone(),
                    new_text: op.new_text.clone(),
                    new_pdf_font_name: state.ef.pdf_name.clone(),
                    char_to_gid: state.char_to_gid.clone(),
                    gid_to_advance: state.gid_to_advance.clone(),
                    units_per_em: state.units_per_em,
                    font_size_override: op.font_size_override,
                    char_spacing: op.char_spacing,
                    font_scale: op.font_scale,
                    char_spacing_em: op.char_spacing_em,
                    fit: op.fit,
                });
            }

            // Rewrite page content streams and replace /Contents.
            let (new_content, fonts_used) =
                crate::replace::rewrite_page_streams(&self.inner, item.page_id, &resolved);
            set_page_contents(&mut self.inner, item.page_id, new_content)?;

            // Only register fonts that were actually used in the rewritten stream.
            // This avoids overwriting existing font entries when no replacement matched.
            let mut registered: std::collections::HashSet<Vec<u8>> =
                std::collections::HashSet::new();
            for op in &item.ops {
                let state = embedded
                    .get(&op.font_idx)
                    .ok_or(Error::InvalidFont(op.font_idx))?;
                if fonts_used.contains(&state.ef.pdf_name)
                    && registered.insert(state.ef.pdf_name.clone())
                {
                    add_font_to_resources(
                        &mut self.inner,
                        item.page_id,
                        &state.ef.pdf_name,
                        state.ef.type0_id,
                    )?;
                }
            }

            // Also rewrite Form XObject streams — Chrome/Skia PDFs store all text
            // inside Form XObjects, not in the page content streams above.
            let xobj_rewrites =
                crate::replace::rewrite_form_xobject_streams(&self.inner, item.page_id, &resolved);
            for (xobj_id, new_xobj_content, xobj_fonts_used) in xobj_rewrites {
                replace_stream_content(&mut self.inner, xobj_id, new_xobj_content);
                // Register new fonts in the XObject's own /Resources/Font.
                let mut xobj_registered: std::collections::HashSet<Vec<u8>> =
                    std::collections::HashSet::new();
                for op in &item.ops {
                    let font_idx = op.font_idx;
                    let state = embedded
                        .get(&font_idx)
                        .ok_or(Error::InvalidFont(font_idx))?;
                    if xobj_fonts_used.contains(&state.ef.pdf_name)
                        && xobj_registered.insert(state.ef.pdf_name.clone())
                    {
                        add_font_to_xobject_resources(
                            &mut self.inner,
                            xobj_id,
                            &state.ef.pdf_name,
                            state.ef.type0_id,
                        )?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Replace after expanding the subset of the font already in the PDF.
    pub(super) fn apply_resubset_replacements(&mut self) -> Result<()> {
        use crate::resubset::{ResubsetWork, find_fonts_for_text};
        use std::collections::HashMap as HM;

        // Collect (page_id, op) pairs.
        let resubset_items: Vec<(ObjectId, crate::replace::TextReplaceResubsetOp)> = self
            .pending
            .iter()
            .flat_map(|page| {
                page.ops.iter().filter_map(|op| {
                    if let PendingOp::ReplaceResubset(r) = op {
                        Some((
                            page.page_id,
                            crate::replace::TextReplaceResubsetOp {
                                old_text: r.old_text.clone(),
                                new_text: r.new_text.clone(),
                                font_bytes: r.font_bytes.clone(),
                                wrap: r.wrap.clone(),
                                fit: r.fit,
                            },
                        ))
                    } else {
                        None
                    }
                })
            })
            .collect();

        if !resubset_items.is_empty() {
            // All page IDs in the document (to re-encode pages that use the font).
            let all_page_ids: Vec<ObjectId> = self.inner.page_iter().collect();

            // Group by font_name → ResubsetWork.
            let mut by_font: HM<Vec<u8>, ResubsetWork> = HM::new();
            for (page_id, op) in resubset_items {
                let font_names = find_fonts_for_text(&self.inner, page_id, &op.old_text);
                for font_name in font_names {
                    let work = by_font
                        .entry(font_name.clone())
                        .or_insert_with(|| ResubsetWork {
                            font_name: font_name.clone(),
                            font_bytes: op.font_bytes.clone(),
                            replacements: Vec::new(),
                            wrap_params_by_old_text: HM::new(),
                            fit_by_old_text: HM::new(),
                        });
                    work.replacements
                        .push((page_id, op.old_text.clone(), op.new_text.clone()));
                    // Add wrap params if present.
                    if let Some(wp) = &op.wrap {
                        work.wrap_params_by_old_text
                            .insert(op.old_text.clone(), wp.clone());
                    }
                    if let Some(fit) = op.fit {
                        work.fit_by_old_text.insert(op.old_text.clone(), fit);
                    }
                }
            }

            for (_, work) in by_font {
                crate::resubset::resubset_and_replace(&mut self.inner, &work, &all_page_ids)?;
            }
        }
        Ok(())
    }

    /// Replace using the font already embedded in the PDF.
    pub(super) fn apply_preserve_replacements(&mut self) -> Result<()> {
        struct PreserveWork {
            page_id: ObjectId,
            ops: Vec<(String, String, Option<crate::replace::FitParams>)>,
        }
        let work: Vec<PreserveWork> = self
            .pending
            .iter()
            .filter_map(|page| {
                let ops: Vec<_> = page
                    .ops
                    .iter()
                    .filter_map(|op| {
                        if let PendingOp::ReplacePreserve(r) = op {
                            Some((r.old_text.clone(), r.new_text.clone(), r.fit))
                        } else {
                            None
                        }
                    })
                    .collect();
                if ops.is_empty() {
                    None
                } else {
                    Some(PreserveWork {
                        page_id: page.page_id,
                        ops,
                    })
                }
            })
            .collect();

        for item in work {
            let preserve_ops: Vec<crate::replace::TextReplacePreserveOp> = item
                .ops
                .into_iter()
                .map(
                    |(old_text, new_text, fit)| crate::replace::TextReplacePreserveOp {
                        old_text,
                        new_text,
                        fit,
                    },
                )
                .collect();
            let new_content = crate::replace::rewrite_page_streams_preserve_font(
                &self.inner,
                item.page_id,
                &preserve_ops,
                None,
            )?;
            // Matches are also counted inside Form XObjects, so rewrite
            // those with each form's own fonts as well.
            let xobj_rewrites = crate::replace::rewrite_form_xobject_streams_preserve_font(
                &self.inner,
                item.page_id,
                &preserve_ops,
            )?;
            for (xobj_id, content) in xobj_rewrites {
                replace_stream_content(&mut self.inner, xobj_id, content);
            }
            set_page_contents(&mut self.inner, item.page_id, new_content)?;
        }
        Ok(())
    }
}
