//! Drawing annotation appearance streams over the page content.

use lopdf::{Dictionary, Object};
use tiny_skia::Transform;

use super::annot_ap;
use super::interp::{Frame, Renderer, matrix_of};
use super::obj::{Res, Resources, num_array};

/// `/F` bit 2: do not display or print.
const FLAG_HIDDEN: i64 = 1 << 1;
/// `/F` bit 3: print the annotation.
const FLAG_PRINT: i64 = 1 << 2;
/// `/F` bit 6: do not display on screen (may still print).
const FLAG_NO_VIEW: i64 = 1 << 5;

/// Most annotations drawn on one page.
const MAX_ANNOTATIONS: usize = 10_000;

/// Which annotations [`RenderOptions`](super::RenderOptions) draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum AnnotationMode {
    /// Draw annotations as a viewer shows them on screen: skip `Hidden`
    /// and `NoView` ones (the default).
    #[default]
    View,
    /// Draw annotations as they print: only those with the `Print` flag,
    /// skipping `Hidden` ones.
    Print,
    /// Draw no annotations, only the page content.
    None,
}

impl<'a> Renderer<'a> {
    /// Draw the normal appearance (`/AP /N`) of each visible annotation of
    /// `page`, mapped onto its `/Rect`, with `base` the page's default user
    /// space → device transform.
    pub(crate) fn draw_annotations(
        &mut self,
        page: &'a Dictionary,
        base: Transform,
        mode: AnnotationMode,
    ) {
        if mode == AnnotationMode::None {
            return;
        }
        let res = self.res;
        let Some(annots) = page
            .get(b"Annots")
            .ok()
            .and_then(|o| res.resolve(o))
            .and_then(|o| o.as_array().ok())
        else {
            return;
        };
        let acroform = res
            .doc
            .catalog()
            .ok()
            .and_then(|c| c.get(b"AcroForm").ok())
            .and_then(|o| res.dict(o));
        for annot in annots.iter().take(MAX_ANNOTATIONS) {
            let Some(dict) = res.dict(annot) else {
                continue;
            };
            if !visible(&res, dict, mode) {
                continue;
            }
            if let Some(oc) = dict.get(b"OC").ok()
                && self.oc_hidden(oc)
            {
                continue;
            }
            let form =
                appearance(&res, dict).filter(|_| !annot_ap::needs_rebuild(&res, dict, acroform));
            let Some(form) = form else {
                if let Some(g) = annot_ap::generate(&res, dict, acroform) {
                    self.reset_state(base);
                    self.gs.fill_alpha = g.alpha;
                    self.gs.stroke_alpha = g.alpha;
                    self.gs.blend = g.blend;
                    self.run(
                        g.content.as_bytes(),
                        Frame {
                            resources: Resources {
                                dict: Some(g.resources),
                                parent: None,
                            },
                            base,
                        },
                    );
                }
                continue;
            };
            let Some(placement) = placement(&res, dict, form) else {
                continue;
            };
            self.reset_state(base.pre_concat(placement));
            self.draw_form(
                form,
                Frame {
                    resources: Resources {
                        dict: None,
                        parent: None,
                    },
                    base,
                },
                false,
            );
        }
    }
}

fn visible(res: &Res, annot: &Dictionary, mode: AnnotationMode) -> bool {
    let flags = annot.get(b"F").ok().and_then(|o| res.int(o)).unwrap_or(0);
    if flags & FLAG_HIDDEN != 0 {
        return false;
    }
    match mode {
        AnnotationMode::View => flags & FLAG_NO_VIEW == 0,
        AnnotationMode::Print => flags & FLAG_PRINT != 0,
        AnnotationMode::None => false,
    }
}

/// The normal appearance stream, choosing the `/AS` state when `/N` is a
/// dictionary of appearance states.
fn appearance<'a>(res: &Res<'a>, annot: &'a Dictionary) -> Option<&'a Object> {
    let ap = res.dict(annot.get(b"AP").ok()?)?;
    let normal = ap.get(b"N").ok()?;
    if res.stream(normal).is_some() {
        return Some(normal);
    }
    let states = res.dict(normal)?;
    let state = annot.get(b"AS").ok().and_then(|o| res.name(o))?;
    let form = states.get(state).ok()?;
    res.stream(form).map(|_| form)
}

/// Matrix `A` of PDF 32000-1 §12.5.5: maps the appearance's transformed
/// `/BBox` onto the annotation `/Rect`. The form's own `/Matrix` is applied
/// by `draw_form`.
fn placement(res: &Res, annot: &Dictionary, form: &Object) -> Option<Transform> {
    let rect = annot
        .get(b"Rect")
        .ok()
        .and_then(|o| num_array(res, o))
        .filter(|v| v.len() >= 4)?;
    let (rx0, rx1) = (rect[0].min(rect[2]), rect[0].max(rect[2]));
    let (ry0, ry1) = (rect[1].min(rect[3]), rect[1].max(rect[3]));
    let dict = &res.stream(form)?.dict;
    let bbox = dict
        .get(b"BBox")
        .ok()
        .and_then(|o| num_array(res, o))
        .filter(|v| v.len() >= 4)?;
    let matrix = matrix_of(res, dict);
    let mut corners = [
        tiny_skia::Point::from_xy(bbox[0], bbox[1]),
        tiny_skia::Point::from_xy(bbox[2], bbox[1]),
        tiny_skia::Point::from_xy(bbox[2], bbox[3]),
        tiny_skia::Point::from_xy(bbox[0], bbox[3]),
    ];
    matrix.map_points(&mut corners);
    let (mut bx0, mut by0, mut bx1, mut by1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in corners {
        bx0 = bx0.min(p.x);
        by0 = by0.min(p.y);
        bx1 = bx1.max(p.x);
        by1 = by1.max(p.y);
    }
    let (bw, bh) = (bx1 - bx0, by1 - by0);
    if !(bw.is_finite() && bh.is_finite()) {
        return None;
    }
    // A degenerate box (e.g. a zero-width line appearance) keeps scale 1 on
    // that axis instead of blowing up.
    let sx = if bw.abs() > 1e-6 {
        (rx1 - rx0) / bw
    } else {
        1.0
    };
    let sy = if bh.abs() > 1e-6 {
        (ry1 - ry0) / bh
    } else {
        1.0
    };
    let t = Transform::from_row(sx, 0.0, 0.0, sy, rx0 - bx0 * sx, ry0 - by0 * sy);
    (sx.is_finite() && sy.is_finite()).then_some(t)
}
