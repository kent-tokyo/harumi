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
use lopdf::{Dictionary, Object, Stream};

#[cfg(feature = "image")]
use super::helpers::add_xobject_to_resources;
use super::helpers::{add_font_to_resources, append_to_contents, wrap_page_contents_in_q_q};
use super::types::{PendingOp, PendingPage};

#[cfg(feature = "draw")]
use super::helpers::add_ext_gstate_to_resources;
use super::types::Document;

/// Resolved data needed by all finalization passes that emit or replace text.
pub(super) struct EmbedState {
    pub(super) ef: EmbeddedFont,
    pub(super) char_to_gid: BTreeMap<char, u16>,
    pub(super) gid_to_advance: BTreeMap<u16, u16>,
    pub(super) units_per_em: u16,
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
        if self.redacted {
            // Drop the content that redaction replaced.
            super::structure::prune_unreachable(&mut self.inner);
        }
        if self.pending.is_empty() && self.pending_bookmarks.is_empty() {
            return Ok(());
        }

        // Pass 1: collect all chars per font across every page (single subset per font).
        let font_chars = self.collect_pending_font_chars();

        // Pass 2: subset + embed each font once, keep char→GID map alongside.
        let embedded = self.embed_pending_fonts(&font_chars)?;

        // The replacement passes run first: they rewrite existing content streams.
        self.apply_replacements(&embedded)?;
        self.apply_resubset_replacements()?;
        self.apply_preserve_replacements()?;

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
