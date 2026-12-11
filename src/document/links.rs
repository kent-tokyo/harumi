//! Reading link annotations.

use lopdf::Object;

use super::dest::{DestResolver, ItemTarget, deref, deref_dict};
use super::types::Document;
use crate::error::{Error, Result};
use crate::extract::{PageGeometry, page_geometry, transform_page_point};

/// Most link annotations read from one page by [`Document::links`].
const MAX_LINKS_PER_PAGE: usize = 100_000;

/// A link annotation, as returned by [`Document::links`].
///
/// Coordinates are page-local PDF points with a bottom-left origin, after
/// the CropBox origin, `/UserUnit` and `/Rotate` are applied, the same space
/// as [`TextFragment`](crate::TextFragment) boxes.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "json", derive(serde::Serialize))]
pub struct Link {
    /// Clickable area as `[x, y, width, height]`, the same layout
    /// [`PageHandle::add_link_url`](crate::PageHandle::add_link_url) takes.
    pub rect: [f32; 4],
    /// `/QuadPoints` regions, each as four `(x, y)` corners
    /// `[x1, y1, x2, y2, x3, y3, x4, y4]`, when the annotation has them.
    /// Viewers that honour them use these instead of `rect`.
    pub quad_points: Vec<[f32; 8]>,
    /// What the link does.
    pub target: LinkTarget,
}

/// Target of a [`Link`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "json", derive(serde::Serialize))]
pub enum LinkTarget {
    /// Open a URI (`/A << /S /URI >>`).
    Uri(String),
    /// Go to a place in this document (`/Dest` or `/A << /S /GoTo >>`,
    /// named destinations resolved through `/Dests` and `/Names`).
    Page {
        /// Target page, 1-based.
        page: u32,
        /// Left edge to scroll to, in the target page's page-local points.
        x: Option<f32>,
        /// Top edge to scroll to, in the target page's page-local points
        /// (bottom-left origin).
        y: Option<f32>,
        /// Zoom factor (`1.0` = 100%), when the destination sets one.
        zoom: Option<f32>,
    },
    /// Go to another file (`GoToR` or `GoToE`).
    Remote {
        /// File specification, when given.
        file: Option<String>,
        /// Named destination in that file, when given as a name or string.
        dest: Option<String>,
    },
    /// Launch an application or open a file (`Launch`).
    Launch {
        /// File specification, when given.
        file: Option<String>,
    },
    /// A named viewer action such as `NextPage` or `PrevPage`.
    Named(String),
    /// An internal destination that does not resolve to a page of this
    /// document, or a link with no target.
    Unresolved,
    /// Any other action type, by its `/S` name (e.g. `JavaScript`).
    Other(String),
}

impl Document {
    /// Reads the link annotations of a page (1-based), in `/Annots` order.
    ///
    /// Each [`Link`] carries its clickable area in page-local points (CropBox,
    /// UserUnit and rotation normalized, like text extraction) and its target:
    /// a URI, a page in this document (explicit or named destination, through
    /// `/Dest` or a GoTo action), or another action kind.
    ///
    /// Only links already in the document are read. Links added with
    /// [`PageHandle::add_link_url`](crate::PageHandle::add_link_url) on this
    /// `Document` are included, since they are stored as annotations directly.
    ///
    /// ```
    /// # fn main() -> harumi::Result<()> {
    /// let mut doc = harumi::Document::new((595.0, 842.0))?;
    /// doc.insert_blank_page(1, (595.0, 842.0))?;
    /// doc.page(1)?.add_link_url([72.0, 700.0, 100.0, 14.0], "https://example.com")?;
    /// doc.page(1)?.add_link_internal([72.0, 680.0, 100.0, 14.0], 2)?;
    ///
    /// let links = doc.links(1)?;
    /// assert_eq!(links[0].target, harumi::LinkTarget::Uri("https://example.com".into()));
    /// assert!(matches!(links[1].target, harumi::LinkTarget::Page { page: 2, .. }));
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    /// Returns [`Error::PageNotFound`] if `page` is out of range.
    pub fn links(&self, page: u32) -> Result<Vec<Link>> {
        let doc = &self.inner;
        let pages = doc.get_pages();
        let page_id = *pages.get(&page).ok_or(Error::PageNotFound(page))?;
        let Some(page_dict) = doc.get_object(page_id).ok().and_then(|o| o.as_dict().ok()) else {
            return Ok(Vec::new());
        };
        let Some(Object::Array(annots)) = page_dict.get(b"Annots").ok().and_then(|o| deref(doc, o))
        else {
            return Ok(Vec::new());
        };
        let geometry = page_geometry(doc, page_id);
        let mut resolver = DestResolver::new(doc);
        let mut links = Vec::new();
        for annot in annots.iter().take(MAX_LINKS_PER_PAGE) {
            let Some(dict) = deref_dict(doc, annot) else {
                continue;
            };
            let is_link = matches!(
                dict.get(b"Subtype").ok().and_then(|o| deref(doc, o)),
                Some(Object::Name(n)) if n == b"Link"
            );
            if !is_link {
                continue;
            }
            let Some(raw_rect) = numbers(doc, dict.get(b"Rect").ok()).filter(|v| v.len() >= 4)
            else {
                continue;
            };
            let rect = page_rect(geometry, &raw_rect[..4]);
            let quad_points = numbers(doc, dict.get(b"QuadPoints").ok())
                .map(|v| {
                    v.as_chunks::<8>()
                        .0
                        .iter()
                        .map(|q| {
                            let mut out = [0.0; 8];
                            for (i, p) in q.as_chunks::<2>().0.iter().enumerate() {
                                let (x, y) = transform_page_point(geometry, p[0], p[1]);
                                out[i * 2] = x;
                                out[i * 2 + 1] = y;
                            }
                            out
                        })
                        .collect()
                })
                .unwrap_or_default();
            let target = match resolver.item_target(dict) {
                Some(t) => convert_target(doc, &pages, t),
                None => LinkTarget::Unresolved,
            };
            links.push(Link {
                rect,
                quad_points,
                target,
            });
        }
        Ok(links)
    }
}

fn convert_target(
    doc: &lopdf::Document,
    pages: &std::collections::BTreeMap<u32, lopdf::ObjectId>,
    target: ItemTarget,
) -> LinkTarget {
    match target {
        ItemTarget::Dest(d) => {
            let Some((page, page_id)) = d.page.and_then(|p| pages.get(&p).map(|id| (p, *id)))
            else {
                return LinkTarget::Unresolved;
            };
            let geometry = page_geometry(doc, page_id);
            // Map the destination's (left, top) into the target page's space.
            // A missing coordinate stays missing ("keep current").
            let (x, y) = match (d.left, d.top) {
                (None, None) => (None, None),
                (left, top) => {
                    let [x0, y0, x1, y1] = geometry.crop_box;
                    let (px, py) = transform_page_point(
                        geometry,
                        left.unwrap_or(x0.min(x1)),
                        top.unwrap_or(y0.max(y1)),
                    );
                    match geometry.rotate.rem_euclid(360) {
                        // At 90/270 the PDF x axis becomes the page y axis.
                        90 | 270 => (top.map(|_| px), left.map(|_| py)),
                        _ => (left.map(|_| px), top.map(|_| py)),
                    }
                }
            };
            LinkTarget::Page {
                page,
                x,
                y,
                zoom: d.zoom,
            }
        }
        ItemTarget::UnresolvedDest => LinkTarget::Unresolved,
        ItemTarget::Uri(u) => LinkTarget::Uri(u),
        ItemTarget::Remote { file, dest } => LinkTarget::Remote { file, dest },
        ItemTarget::Launch { file } => LinkTarget::Launch { file },
        ItemTarget::Named(n) => LinkTarget::Named(n),
        ItemTarget::Other(s) => LinkTarget::Other(s),
    }
}

/// `[x0, y0, x1, y1]` in default user space → page-local `[x, y, w, h]`.
fn page_rect(geometry: PageGeometry, r: &[f32]) -> [f32; 4] {
    let (ax, ay) = transform_page_point(geometry, r[0], r[1]);
    let (bx, by) = transform_page_point(geometry, r[2], r[3]);
    let (x0, x1) = (ax.min(bx), ax.max(bx));
    let (y0, y1) = (ay.min(by), ay.max(by));
    [x0, y0, x1 - x0, y1 - y0]
}

fn numbers(doc: &lopdf::Document, obj: Option<&Object>) -> Option<Vec<f32>> {
    let Object::Array(arr) = deref(doc, obj?)? else {
        return None;
    };
    arr.iter()
        .map(|o| match deref(doc, o)? {
            Object::Integer(i) => Some(*i as f32),
            Object::Real(r) if r.is_finite() => Some(*r as f32),
            _ => None,
        })
        .collect()
}
