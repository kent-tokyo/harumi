//! Writing the queued operations into the PDF objects.

use std::collections::{BTreeMap, HashMap};

use crate::{
    content::text::text_stream,
    error::{Error, Result},
    font::{
        EmbeddedFont,
        embed::{EmbedParams, embed_cid_font},
        face::Face,
        subset::subset_font,
    },
};
use lopdf::{Dictionary, Object, ObjectId, Stream};

#[cfg(feature = "image")]
use super::helpers::add_xobject_to_resources;
use super::helpers::{
    add_font_to_resources, add_font_to_xobject_resources, append_to_contents,
    wrap_page_contents_in_q_q,
};
use super::types::{PendingOp, PendingPage};

#[cfg(feature = "draw")]
use super::helpers::add_ext_gstate_to_resources;
use super::types::Document;

/// Resolved data needed by all finalization passes that emit or replace text.
pub(super) struct EmbedState {
    ef: EmbeddedFont,
    char_to_gid: BTreeMap<char, u16>,
    gid_to_advance: BTreeMap<u16, u16>,
    units_per_em: u16,
}

/// Collect every key of every `/Font` resource dictionary in the document.
fn existing_font_resource_names(doc: &lopdf::Document) -> std::collections::HashSet<Vec<u8>> {
    use lopdf::Object;
    let mut names = std::collections::HashSet::new();
    let mut add_dict = |d: &lopdf::Dictionary| {
        for (k, _) in d.iter() {
            names.insert(k.clone());
        }
    };
    for obj in doc.objects.values() {
        let dict = match obj {
            Object::Dictionary(d) => d,
            Object::Stream(s) => &s.dict,
            _ => continue,
        };
        // `/Font` directly (a resources dictionary object) or inside an
        // inline `/Resources` dictionary (page / form XObject).
        let mut font_entries = Vec::new();
        if let Ok(f) = dict.get(b"Font") {
            font_entries.push(f);
        }
        if let Ok(Object::Dictionary(res)) = dict.get(b"Resources")
            && let Ok(f) = res.get(b"Font")
        {
            font_entries.push(f);
        }
        for font in font_entries {
            match font {
                Object::Dictionary(d) => add_dict(d),
                Object::Reference(id) => {
                    if let Ok(Object::Dictionary(d)) = doc.get_object(*id) {
                        add_dict(d);
                    }
                }
                _ => {}
            }
        }
    }
    names
}

/// `HR{idx}`, or `HR{idx}_{n}` when that name is already in use.
fn unique_font_resource_name(
    font_idx: u32,
    taken: &mut std::collections::HashSet<Vec<u8>>,
) -> Vec<u8> {
    let base = format!("HR{font_idx}");
    let mut name = base.clone().into_bytes();
    let mut n = 1u32;
    while taken.contains(&name) {
        name = format!("{base}_{n}").into_bytes();
        n += 1;
    }
    taken.insert(name.clone());
    name
}

impl Document {
    /// Subsets fonts, embeds them, and injects all pending content streams.
    pub(super) fn finalize(&mut self) -> Result<()> {
        if self.finalized && !self.pending.is_empty() {
            return Err(Error::InvalidInput(
                "save() called again after content was already written; create a new Document"
                    .into(),
            ));
        }
        if self.pending.is_empty() && self.pending_bookmarks.is_empty() {
            return Ok(());
        }

        // Pass 1: collect all chars per font across every page (single subset per font).
        let font_chars = self.collect_pending_font_chars();

        // Pass 2: subset + embed each font once, keep char→GID map alongside.
        let embedded = self.embed_pending_fonts(&font_chars)?;

        // Replace pass: rewrite existing content streams for pages with Replace ops.
        {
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
                let new_stream_id = self
                    .inner
                    .add_object(Object::Stream(Stream::new(Dictionary::new(), new_content)));
                self.inner
                    .get_object_mut(item.page_id)?
                    .as_dict_mut()?
                    .set("Contents", Object::Reference(new_stream_id));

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
                let xobj_rewrites = crate::replace::rewrite_form_xobject_streams(
                    &self.inner,
                    item.page_id,
                    &resolved,
                );
                for (xobj_id, new_xobj_content, xobj_fonts_used) in xobj_rewrites {
                    // Update the XObject stream content (decompressed, no filter).
                    if let Ok(obj) = self.inner.get_object_mut(xobj_id)
                        && let Ok(stream) = obj.as_stream_mut()
                    {
                        stream.dict.remove(b"Filter");
                        stream.dict.remove(b"DecodeParms");
                        stream
                            .dict
                            .set("Length", Object::Integer(new_xobj_content.len() as i64));
                        stream.content = new_xobj_content;
                        stream.allows_compression = false;
                    }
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
        }

        // ReplaceResubset pass: expand font subset and re-encode before replacement.
        {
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
                        let work =
                            by_font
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
        }

        // ReplacePreserve pass: rewrite streams using the font already embedded in the PDF.
        {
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
                    if let Ok(stream) = self
                        .inner
                        .get_object_mut(xobj_id)
                        .and_then(|o| o.as_stream_mut())
                    {
                        stream.dict.remove(b"Filter");
                        stream.dict.remove(b"DecodeParms");
                        stream
                            .dict
                            .set("Length", Object::Integer(content.len() as i64));
                        stream.content = content;
                        stream.allows_compression = false;
                    }
                }
                let new_stream_id = self
                    .inner
                    .add_object(Object::Stream(Stream::new(Dictionary::new(), new_content)));
                self.inner
                    .get_object_mut(item.page_id)?
                    .as_dict_mut()?
                    .set("Contents", Object::Reference(new_stream_id));
            }
        }

        // Pass 3: build one content stream per page and update /Resources.
        let pending = std::mem::take(&mut self.pending);
        for page in pending {
            self.emit_pending_page(page, &embedded)?;
        }

        self.build_outlines_from_bookmarks()?;
        self.finalized = true;
        Ok(())
    }

    /// Collects and deduplicates characters needed by pending font-backed operations.
    ///
    /// Kept separate from finalization so font collection remains an independently
    /// testable, side-effect-free phase of the save pipeline.
    pub(super) fn collect_pending_font_chars(&self) -> HashMap<u32, Vec<char>> {
        let mut font_chars: HashMap<u32, Vec<char>> = HashMap::new();
        for page in &self.pending {
            for op in &page.ops {
                match op {
                    PendingOp::Text(t) => {
                        font_chars
                            .entry(t.font.0)
                            .or_default()
                            .extend(t.text.chars());
                    }
                    PendingOp::Replace(r) => {
                        font_chars
                            .entry(r.font.0)
                            .or_default()
                            .extend(r.new_text.chars());
                    }
                    PendingOp::ReplacePreserve(_) => {}
                    PendingOp::ReplaceResubset(_) => {}
                    #[cfg(feature = "draw")]
                    PendingOp::Draw(_) => {}
                }
            }
        }
        for chars in font_chars.values_mut() {
            chars.sort_unstable();
            chars.dedup();
        }
        font_chars
    }

    /// Subsets and embeds every font required by the pending operations once.
    ///
    /// Keeping this phase separate from content-stream rewriting makes the
    /// font contract explicit: all later passes consume the same resolved
    /// character/GID and advance-width maps.
    pub(super) fn embed_pending_fonts(
        &mut self,
        font_chars: &HashMap<u32, Vec<char>>,
    ) -> Result<HashMap<u32, EmbedState>> {
        let mut embedded = HashMap::new();
        // Resource names already used by fonts in the document (e.g. `/HR0` from
        // a previous harumi save).  Reusing one would overwrite that entry in the
        // page's /Font dictionary and corrupt the existing text.
        let mut taken = existing_font_resource_names(&self.inner);

        for (&font_idx, chars) in font_chars {
            let raw = self
                .raw_fonts
                .get(font_idx as usize)
                .ok_or(Error::InvalidFont(font_idx))?;
            let subset = subset_font(&raw.ttf_bytes, chars)?;
            let char_to_gid = subset.char_to_gid.clone();
            let face =
                Face::parse(&raw.ttf_bytes, 0).map_err(|e| Error::FontParse(e.to_string()))?;
            let bb = face.global_bounding_box();
            let upm = face.units_per_em() as f64;
            let scale = |v: i16| -> i32 { (v as f64 * 1000.0 / upm).round() as i32 };
            let font_name = format!("HARUMI+HR{}", font_idx);
            let pdf_name = unique_font_resource_name(font_idx, &mut taken);
            let saved_gid_to_char = subset.gid_to_char.clone();
            let saved_gid_to_advance = subset.gid_to_advance.clone();
            let params = EmbedParams {
                font_name: &font_name,
                subset_bytes: subset.bytes,
                gid_to_char: subset.gid_to_char,
                gid_to_advance: subset.gid_to_advance,
                units_per_em: subset.units_per_em,
                font_bbox: [
                    scale(bb.x_min),
                    scale(bb.y_min),
                    scale(bb.x_max),
                    scale(bb.y_max),
                ],
                ascent: scale(face.ascender()),
                descent: scale(face.descender()),
                cap_height: scale(face.capital_height().unwrap_or(face.ascender())),
                font_kind: subset.font_kind,
            };
            let type0_id = embed_cid_font(&mut self.inner, params)?;
            let units_per_em = face.units_per_em();

            embedded.insert(
                font_idx,
                EmbedState {
                    ef: EmbeddedFont {
                        type0_id,
                        pdf_name,
                        gid_to_char: saved_gid_to_char,
                        gid_to_advance: saved_gid_to_advance.clone(),
                        units_per_em,
                    },
                    char_to_gid,
                    gid_to_advance: saved_gid_to_advance,
                    units_per_em,
                },
            );
        }

        Ok(embedded)
    }

    /// Emits one page's pending operations and registers the resources it uses.
    ///
    /// This is the page-local third pass of [`Self::finalize`]. Keeping it
    /// isolated makes the ordering contract explicit while leaving font
    /// collection/embedding independent from stream emission.
    pub(super) fn emit_pending_page(
        &mut self,
        page: PendingPage,
        embedded: &HashMap<u32, EmbedState>,
    ) -> Result<()> {
        let page_id = page.page_id;
        let mut page_stream = Vec::new();
        let mut registered_fonts: Vec<u32> = Vec::new();

        #[cfg(feature = "draw")]
        let mut gs_registry = crate::draw::ExtGStateRegistry::new();
        #[cfg(feature = "image")]
        let mut xobj_entries: Vec<(String, lopdf::ObjectId)> = Vec::new();
        #[cfg(feature = "image")]
        let mut xobj_counter: u32 = 0;

        for op in &page.ops {
            match op {
                PendingOp::Replace(_) => {}         // handled in the replacement pass
                PendingOp::ReplacePreserve(_) => {} // handled in the replacement pass
                PendingOp::ReplaceResubset(_) => {} // handled in the replacement pass
                PendingOp::Text(t) => {
                    let state = embedded
                        .get(&t.font.0)
                        .ok_or(Error::InvalidFont(t.font.0))?;
                    let chars: Vec<char> = t.text.chars().collect();
                    #[cfg(feature = "draw")]
                    let gs_opt = if t.opacity < 1.0 {
                        Some(gs_registry.register(t.opacity))
                    } else {
                        None
                    };
                    #[cfg(not(feature = "draw"))]
                    let gs_opt: Option<String> = None;
                    let fragment = text_stream(
                        &state.ef.pdf_name,
                        t.font_size,
                        t.x,
                        t.y,
                        t.rotation_degrees,
                        &chars,
                        &state.char_to_gid,
                        t.render_mode,
                        t.color,
                        gs_opt.as_deref(),
                        t.bold,
                        t.italic,
                        t.char_spacing,
                    );
                    page_stream.extend_from_slice(&fragment);
                    if !registered_fonts.contains(&t.font.0) {
                        registered_fonts.push(t.font.0);
                    }
                }
                #[cfg(feature = "draw")]
                PendingOp::Draw(draw_op) => {
                    use crate::draw::{DrawOp, shapes};
                    match draw_op {
                        DrawOp::Rect {
                            rect,
                            color,
                            opacity,
                        } => {
                            let gs = gs_registry.register(*opacity);
                            page_stream.extend(shapes::rect_stream(rect, *color, &gs));
                        }
                        DrawOp::RectStroke {
                            rect,
                            color,
                            line_width,
                            opacity,
                        } => {
                            let gs = gs_registry.register(*opacity);
                            page_stream.extend(shapes::rect_stroke_stream(
                                rect,
                                *color,
                                *line_width,
                                &gs,
                            ));
                        }
                        DrawOp::Line {
                            from,
                            to,
                            color,
                            width,
                            opacity,
                            dash,
                        } => {
                            let gs = gs_registry.register(*opacity);
                            page_stream.extend(shapes::line_stream(
                                from,
                                to,
                                *color,
                                *width,
                                &gs,
                                dash.as_ref()
                                    .map(|pattern| (pattern.array.as_slice(), pattern.phase)),
                            ));
                        }
                        DrawOp::Polygon {
                            points,
                            color,
                            opacity,
                            filled,
                            stroke_width,
                        } => {
                            let gs = gs_registry.register(*opacity);
                            page_stream.extend(shapes::polygon_stream(
                                points,
                                *color,
                                &gs,
                                *filled,
                                *stroke_width,
                            ));
                        }
                        DrawOp::Polyline {
                            points,
                            color,
                            width,
                            opacity,
                            dash,
                        } => {
                            let gs = gs_registry.register(*opacity);
                            page_stream.extend(shapes::polyline_stream(
                                points,
                                *color,
                                *width,
                                &gs,
                                dash.as_ref()
                                    .map(|pattern| (pattern.array.as_slice(), pattern.phase)),
                            ));
                        }
                        DrawOp::Ellipse {
                            rect,
                            color,
                            opacity,
                            filled,
                            stroke_width,
                        } => {
                            let gs = gs_registry.register(*opacity);
                            page_stream.extend(shapes::ellipse_stream(
                                rect,
                                *color,
                                &gs,
                                *filled,
                                *stroke_width,
                            ));
                        }
                        DrawOp::Path {
                            points,
                            closed,
                            color,
                            opacity,
                            filled,
                            stroke_width,
                        } => {
                            let gs = gs_registry.register(*opacity);
                            page_stream.extend(shapes::path_stream(
                                points,
                                *closed,
                                *color,
                                &gs,
                                *filled,
                                *stroke_width,
                            ));
                        }
                        #[cfg(feature = "image")]
                        DrawOp::Image {
                            bytes,
                            rect,
                            opacity,
                        } => {
                            let img = crate::draw::image::prepare(bytes)?;
                            let xobj_id = crate::draw::image::embed_xobject(&mut self.inner, img)?;
                            let xobj_name = format!("Im{}", xobj_counter);
                            xobj_counter += 1;
                            let gs = gs_registry.register(*opacity);
                            page_stream
                                .extend(crate::draw::image::image_stream(&xobj_name, rect, &gs));
                            xobj_entries.push((xobj_name, xobj_id));
                        }
                    }
                }
            }
        }

        let new_stream_id = self
            .inner
            .add_object(Object::Stream(Stream::new(Dictionary::new(), page_stream)));
        // Isolate existing page CTM before appending, so any unbalanced `cm` in
        // the existing content doesn't affect the newly appended text/draw stream.
        wrap_page_contents_in_q_q(&mut self.inner, page_id)?;
        append_to_contents(&mut self.inner, page_id, new_stream_id)?;

        for font_idx in registered_fonts {
            let state = embedded
                .get(&font_idx)
                .ok_or(Error::InvalidFont(font_idx))?;
            add_font_to_resources(
                &mut self.inner,
                page_id,
                &state.ef.pdf_name,
                state.ef.type0_id,
            )?;
        }

        #[cfg(feature = "draw")]
        if !gs_registry.is_empty() {
            add_ext_gstate_to_resources(&mut self.inner, page_id, gs_registry)?;
        }

        #[cfg(feature = "image")]
        for (name, obj_id) in xobj_entries {
            add_xobject_to_resources(&mut self.inner, page_id, name.as_bytes(), obj_id)?;
        }

        Ok(())
    }
}
