//! Which fallback font families a document needs, without rendering.

use std::collections::HashSet;

use lopdf::{Dictionary, Object, ObjectId};

use super::FallbackFamily;
use super::obj::Res;
use crate::Document;
use crate::error::Result;

/// Deepest Form XObject / pattern / Type3 nesting followed.
const MAX_DEPTH: usize = 16;

#[derive(Default)]
struct Scan {
    seen: HashSet<ObjectId>,
    found: [bool; FallbackFamily::COUNT],
}

impl Scan {
    fn families(&self) -> Vec<FallbackFamily> {
        FallbackFamily::ALL
            .iter()
            .copied()
            .filter(|f| self.found[f.slot()])
            .collect()
    }

    /// Mark the object as visited; false when it was already seen.
    fn first_visit(&mut self, obj: &Object) -> bool {
        match obj {
            Object::Reference(id) => self.seen.insert(*id),
            _ => true,
        }
    }

    fn resources(&mut self, res: &Res, dict: &Dictionary, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        let category = |name: &[u8]| dict.get(name).ok().and_then(|o| res.dict(o));
        if let Some(fonts) = category(b"Font") {
            for (_, font) in fonts.iter() {
                self.font(res, font, depth);
            }
        }
        if let Some(states) = category(b"ExtGState") {
            for (_, gs) in states.iter() {
                if let Some(font) = res
                    .dict(gs)
                    .and_then(|g| g.get(b"Font").ok())
                    .and_then(|o| res.resolve(o))
                    .and_then(|o| o.as_array().ok())
                    .and_then(|a| a.first())
                {
                    self.font(res, font, depth);
                }
            }
        }
        for name in [&b"XObject"[..], b"Pattern"] {
            let Some(entries) = category(name) else {
                continue;
            };
            for (_, obj) in entries.iter() {
                if !self.first_visit(obj) {
                    continue;
                }
                // Form XObjects and tiling patterns carry their own resources;
                // images and shadings have none.
                if let Some(inner) = res
                    .dict(obj)
                    .and_then(|d| d.get(b"Resources").ok())
                    .and_then(|o| res.dict(o))
                {
                    self.resources(res, inner, depth + 1);
                }
            }
        }
    }

    fn font(&mut self, res: &Res, obj: &Object, depth: usize) {
        if !self.first_visit(obj) {
            return;
        }
        let Some(dict) = res.dict(obj) else {
            return;
        };
        if let Some(family) = super::font::needed_fallback(res, dict) {
            self.found[family.slot()] = true;
        }
        // Type3 glyph procedures can draw text in other fonts.
        if let Some(inner) = dict.get(b"Resources").ok().and_then(|o| res.dict(o)) {
            self.resources(res, inner, depth + 1);
        }
    }

    fn page(&mut self, res: &Res, page_id: ObjectId) {
        if let Some(resources) = super::page_resources(res, page_id) {
            self.resources(res, resources, 0);
        }
    }
}

impl Document {
    /// Fallback font families needed to draw the text of `page_number`
    /// (1-indexed): one for each font the page uses that is not embedded,
    /// mapped as [`render_page`](Document::render_page) maps it.
    ///
    /// Only font dictionaries are inspected (the page's, and those of the
    /// Form XObjects, tiling patterns and Type3 fonts it references); nothing
    /// is rasterised and content streams are not parsed. A font listed in the
    /// resources but never used still counts.
    ///
    /// Supplying these families with
    /// [`FontFallbacks::with`](crate::FontFallbacks::with) avoids the
    /// "not embedded" [`RenderWarning`](crate::RenderWarning)s. The renderer
    /// falls back to any other configured family when the preferred one is
    /// missing.
    ///
    /// The result is in a fixed order (SansSerif, Serif, Monospace, Gothic,
    /// Mincho) without duplicates.
    ///
    /// ```
    /// # fn main() -> harumi::Result<()> {
    /// let doc = harumi::Document::new((595.0, 842.0))?;
    /// assert!(doc.fallback_families(1)?.is_empty());
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    /// [`Error::PageNotFound`](crate::Error::PageNotFound) for a bad page
    /// number.
    pub fn fallback_families(&self, page_number: u32) -> Result<Vec<FallbackFamily>> {
        let page_id = self.render_page_id(page_number)?;
        let res = Res::new(&self.inner);
        let mut scan = Scan::default();
        scan.page(&res, page_id);
        Ok(scan.families())
    }

    /// [`fallback_families`](Document::fallback_families) for every page of
    /// the document, merged.
    pub fn fallback_families_all(&self) -> Result<Vec<FallbackFamily>> {
        let res = Res::new(&self.inner);
        let mut scan = Scan::default();
        for page_id in self.inner.get_pages().into_values() {
            scan.page(&res, page_id);
        }
        Ok(scan.families())
    }
}
