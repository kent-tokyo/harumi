//! Collision detection between placed text, images and rules.

use super::regions::{LayoutRegion, LayoutRegionRole, rect_area, rect_intersection};
use super::types::TextFragment;

/// Return the axis-aligned bounding box that covers all fragments in `fragments`
/// as `[x, y, width, height]` in PDF points (origin: bottom-left of the page).
///
/// Each fragment's vertical extent is estimated from its baseline (`y`) and
/// `font_size`: ascender ≈ `font_size × 0.75` above the baseline, descender ≈
/// `font_size × 0.25` below.  This is a good practical approximation for most
/// Latin and CJK fonts; callers that need exact metrics can adjust the returned
/// rectangle manually.
///
/// Returns `None` when `fragments` is empty.
///
/// # Example
///
/// ```no_run
/// # use harumi::{Document, text_fragment_bounds};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let doc = Document::from_file("example.pdf")?;
/// let fragments = doc.extract_text_runs(1)?;
/// if let Some([x, y, w, h]) = text_fragment_bounds(&fragments) {
///     println!("Text occupies ({x}, {y}) size {w}×{h} pt");
/// }
/// # Ok(())
/// # }
/// ```
pub fn text_fragment_bounds(fragments: &[TextFragment]) -> Option<[f32; 4]> {
    let mut x_min = f32::INFINITY;
    let mut x_max = f32::NEG_INFINITY;
    let mut y_min = f32::INFINITY;
    let mut y_max = f32::NEG_INFINITY;

    for frag in fragments {
        if !frag.x.is_finite() || !frag.y.is_finite() || !frag.font_size.is_finite() {
            continue;
        }
        x_min = x_min.min(frag.x);
        x_max = x_max.max(frag.x + frag.width.max(0.0));
        // Baseline at frag.y; ascender ≈ 75 %, descender ≈ 25 % of em height.
        y_min = y_min.min(frag.y - frag.font_size * 0.25);
        y_max = y_max.max(frag.y + frag.font_size * 0.75);
    }

    if !x_min.is_finite() {
        return None;
    }
    Some([
        x_min,
        y_min,
        (x_max - x_min).max(0.0),
        (y_max - y_min).max(0.0),
    ])
}

/// A positioned rectangle for collision detection.
///
/// Coordinates follow the standard PDF convention: `[x, y, width, height]` in PDF points,
/// bottom-left origin.
#[non_exhaustive]
#[derive(Debug, Clone, Default)]
pub struct PlacedBox {
    /// `[x, y, width, height]` in PDF points.
    pub rect: [f32; 4],
}

impl PlacedBox {
    /// Construct a [`PlacedBox`] from a `[x, y, width, height]` rectangle in PDF points.
    pub fn new(rect: [f32; 4]) -> Self {
        Self { rect }
    }
}

/// A pair of overlapping [`PlacedBox`]es returned by [`detect_collisions`].
#[non_exhaustive]
#[derive(Debug, Clone)]
pub struct Collision {
    /// Index of the first box in the input slice.
    pub index_a: usize,
    /// Index of the second box in the input slice.
    pub index_b: usize,
    /// The intersection rectangle `[x, y, width, height]`.
    pub overlap_rect: [f32; 4],
    /// Pre-computed area of [`overlap_rect`](Collision::overlap_rect) in PDF points².
    ///
    /// Equals `overlap_rect[2] * overlap_rect[3]`.  Callers can use this directly
    /// without recomputing to decide collision severity.
    pub overlap_area: f32,
}

/// Detect pairwise axis-aligned bounding-box overlaps between `boxes`.
///
/// Returns one [`Collision`] entry for every pair `(i, j)` where `i < j` and
/// the two boxes intersect.  Adjacent boxes that only share an edge are **not**
/// considered overlapping (the intersection would have zero area).
///
/// # Example
///
/// ```rust
/// use harumi::{PlacedBox, detect_collisions};
///
/// let boxes = vec![
///     PlacedBox::new([0.0, 0.0, 100.0, 50.0]),
///     PlacedBox::new([80.0, 0.0, 100.0, 50.0]),  // overlaps first by 20 pt
///     PlacedBox::new([200.0, 0.0, 50.0, 50.0]),  // no overlap
/// ];
/// let collisions = detect_collisions(&boxes);
/// assert_eq!(collisions.len(), 1);
/// assert_eq!(collisions[0].index_a, 0);
/// assert_eq!(collisions[0].index_b, 1);
/// assert!(collisions[0].overlap_area > 0.0);
/// ```
pub fn detect_collisions(boxes: &[PlacedBox]) -> Vec<Collision> {
    let mut out = Vec::new();
    for (i, box_a) in boxes.iter().enumerate() {
        let [ax, ay, aw, ah] = box_a.rect;
        let ax2 = ax + aw;
        let ay2 = ay + ah;
        for (j, box_b) in boxes.iter().enumerate().skip(i + 1) {
            let [bx, by, bw, bh] = box_b.rect;
            let bx2 = bx + bw;
            let by2 = by + bh;
            let ox = ax.max(bx);
            let oy = ay.max(by);
            let ox2 = ax2.min(bx2);
            let oy2 = ay2.min(by2);
            if ox2 > ox && oy2 > oy {
                let ow = ox2 - ox;
                let oh = oy2 - oy;
                out.push(Collision {
                    index_a: i,
                    index_b: j,
                    overlap_rect: [ox, oy, ow, oh],
                    overlap_area: ow * oh,
                });
            }
        }
    }
    out
}

/// A ruling line or table/box border extracted from a page's vector graphics.
///
/// Coordinates use PDF bottom-left origin, in PDF points.
///
/// Obtain via [`extract_vector_rules`](crate::extract_vector_rules) (free function) or
/// [`crate::Document::extract_vector_rules`] (convenience method on a loaded document).
#[non_exhaustive]
#[derive(Debug, Clone)]
pub struct VectorRule {
    /// Start x coordinate.
    pub x1: f32,
    /// Start y coordinate (bottom-left origin).
    pub y1: f32,
    /// End x coordinate.
    pub x2: f32,
    /// End y coordinate.
    pub y2: f32,
    /// Effective stroke/fill width in PDF points.
    pub line_width: f32,
}

impl VectorRule {
    /// Construct a [`VectorRule`] from endpoint coordinates and a line width.
    pub fn new(x1: f32, y1: f32, x2: f32, y2: f32, line_width: f32) -> Self {
        Self {
            x1,
            y1,
            x2,
            y2,
            line_width,
        }
    }

    /// Returns `true` when the rule spans more in X than Y (approximately horizontal).
    pub fn is_horizontal(&self) -> bool {
        (self.x2 - self.x1).abs() >= (self.y2 - self.y1).abs()
    }

    /// Returns `true` when the rule spans more in Y than X (approximately vertical).
    pub fn is_vertical(&self) -> bool {
        (self.y2 - self.y1).abs() > (self.x2 - self.x1).abs()
    }

    /// Bounding box `[x, y, width, height]` in PDF points, expanded by half the line width.
    pub fn bbox(&self) -> [f32; 4] {
        let half = self.line_width / 2.0;
        let x = self.x1.min(self.x2) - half;
        let y = self.y1.min(self.y2) - half;
        let w = (self.x2 - self.x1).abs() + self.line_width;
        let h = (self.y2 - self.y1).abs() + self.line_width;
        [x, y, w, h]
    }
}

/// Check whether any text rectangle in `text_rects` overlaps a [`VectorRule`].
///
/// Returns a list of `(text_index, rule_index, severity)` tuples for each overlap found.
/// Only overlaps with positive area (excluding mere edge-touches) are reported.
pub fn detect_text_vs_rule_collisions(
    text_rects: &[[f32; 4]],
    rules: &[VectorRule],
) -> Vec<(usize, usize, crate::CollisionSeverity)> {
    let mut out = Vec::new();
    for (ti, &text_rect) in text_rects.iter().enumerate() {
        let text_area = rect_area(text_rect);
        if text_area <= 0.0 {
            continue;
        }
        for (ri, rule) in rules.iter().enumerate() {
            let rule_bbox = rule.bbox();
            if let Some(overlap) = rect_intersection(text_rect, rule_bbox) {
                let overlap_area = rect_area(overlap);
                if overlap_area > 0.0 {
                    let severity =
                        collision_severity(overlap_area, text_area, rect_area(rule_bbox));
                    out.push((ti, ri, severity));
                }
            }
        }
    }
    out
}

/// A minimal placement description for use with [`PageLayoutQuality::from_simple_placements`](crate::PageLayoutQuality::from_simple_placements).
///
/// Downstream crates that compute their own text placements (without going through
/// [`crate::Document::plan_text_for_regions`]) can use this type to feed placements into
/// the layout quality assessment pipeline without needing to construct the
/// `#[non_exhaustive]` [`RegionFitPlan`](crate::RegionFitPlan) / [`LayoutRegion`] types directly.
#[non_exhaustive]
#[derive(Debug, Clone)]
pub struct SimplePlacement {
    /// Caller-assigned identifier for this placement (echoed back in [`LayoutIssue::id`](crate::LayoutIssue::id)).
    pub id: usize,
    /// Bounding box of the source glyphs: `[x, y, width, height]` in PDF points.
    pub source_rect: [f32; 4],
    /// Bounding box of the placed (translated) text: `[x, y, width, height]` in PDF points.
    pub placed_rect: [f32; 4],
    /// Effective font size used for the placed text, in PDF points.
    pub font_size: f32,
    /// Whether the text overflowed its available space.
    pub overflow: bool,
}

impl SimplePlacement {
    /// Construct a new [`SimplePlacement`].
    pub fn new(
        id: usize,
        source_rect: [f32; 4],
        placed_rect: [f32; 4],
        font_size: f32,
        overflow: bool,
    ) -> Self {
        Self {
            id,
            source_rect,
            placed_rect,
            font_size,
            overflow,
        }
    }
}

/// Structural relationship between two overlapping [`LayoutRegion`]s.
///
/// Returned as part of [`ClassifiedCollision`] by [`classify_collisions`].
///
/// Classification priority (highest wins):
/// 1. [`HeaderFooter`](CollisionKind::HeaderFooter) — either region has that role.
/// 2. [`SameRegion`](CollisionKind::SameRegion) — same `row` **and** same `col`.
/// 3. [`SameRow`](CollisionKind::SameRow) — same `row` index.
/// 4. [`AdjacentRow`](CollisionKind::AdjacentRow) — rows differ by exactly 1.
/// 5. [`SameColumn`](CollisionKind::SameColumn) — same `col`, different rows.
/// 6. [`Unknown`](CollisionKind::Unknown) — insufficient info or out-of-range index.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CollisionKind {
    /// Both regions share the same `row` **and** the same `col` index —
    /// they map to the same layout cell.
    SameRegion,
    /// Both regions share the same `row` index but differ in `col`.
    SameRow,
    /// The `row` indices differ by exactly 1.
    AdjacentRow,
    /// Both regions share the same `col` index but differ in `row`.
    SameColumn,
    /// At least one region has [`LayoutRegionRole::HeaderFooter`].
    HeaderFooter,
    /// Insufficient row/column information or out-of-range collision index.
    Unknown,
}

/// How bad a collision is, based on how much of the smaller box it covers.
///
/// Returned as [`ClassifiedCollision::severity`].  Use this to decide whether to
/// ignore a collision, try font shrinking, or escalate to AI text shortening.
///
/// See also the standalone [`collision_severity`] function for callers who work
/// with raw [`PlacedBox`]es rather than [`LayoutRegion`]s.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CollisionSeverity {
    /// Overlap covers less than 5 % of the smaller box — likely a rounding artifact
    /// or a deliberate structural touch (e.g. label/value adjacency).
    Minor,
    /// Overlap covers 5–20 % of the smaller box — visible but may be acceptable
    /// depending on the layout profile (e.g. an overflowing heading).
    Moderate,
    /// Overlap covers more than 20 % of the smaller box — significant enough to
    /// require shrinking, truncation, or AI text shortening.
    Major,
}

/// Compute a [`CollisionSeverity`] from raw box areas.
///
/// `overlap_area` is in PDF points² (from [`Collision::overlap_area`]).
/// `box_a_area` and `box_b_area` are the areas of the two overlapping boxes.
/// The severity is determined by the ratio of the overlap to the *smaller* box area.
///
/// Pass `0.0` for a box area when it is unknown; the function then falls back to
/// absolute thresholds (`< 50 pt²` = Minor, `< 400 pt²` = Moderate, else Major).
///
/// # Example
///
/// ```rust
/// use harumi::{collision_severity, CollisionSeverity};
///
/// // A 10×5 pt overlap in a 20×10 pt box (200 pt²) is 25 % → Major
/// assert_eq!(collision_severity(50.0, 200.0, 400.0), CollisionSeverity::Major);
/// // A 2×2 pt overlap in a 50×20 pt box (1000 pt²) is 0.4 % → Minor
/// assert_eq!(collision_severity(4.0, 1000.0, 2000.0), CollisionSeverity::Minor);
/// ```
pub fn collision_severity(
    overlap_area: f32,
    box_a_area: f32,
    box_b_area: f32,
) -> CollisionSeverity {
    let ref_area = box_a_area.min(box_b_area);
    if ref_area > 0.0 && ref_area.is_finite() {
        let ratio = overlap_area / ref_area;
        if ratio < 0.05 {
            CollisionSeverity::Minor
        } else if ratio < 0.20 {
            CollisionSeverity::Moderate
        } else {
            CollisionSeverity::Major
        }
    } else {
        // Fallback: absolute thresholds when box sizes are unknown
        if overlap_area < 50.0 {
            CollisionSeverity::Minor
        } else if overlap_area < 400.0 {
            CollisionSeverity::Moderate
        } else {
            CollisionSeverity::Major
        }
    }
}

/// A [`Collision`] annotated with the structural relationship between
/// the two overlapping [`LayoutRegion`]s.
///
/// Returned by [`classify_collisions`].
#[non_exhaustive]
#[derive(Debug, Clone)]
pub struct ClassifiedCollision {
    /// The raw geometric collision (indices and overlap rect).
    pub collision: Collision,
    /// Structural classification of the overlap.
    pub kind: CollisionKind,
    /// Role of the region at `collision.index_a`, or `None` if out of bounds.
    pub region_a: Option<LayoutRegionRole>,
    /// Role of the region at `collision.index_b`, or `None` if out of bounds.
    pub region_b: Option<LayoutRegionRole>,
    /// How bad this collision is relative to the smaller of the two involved boxes.
    ///
    /// `Minor` collisions are often structural artefacts; `Major` ones need correction.
    /// Computed from `collision.overlap_area` and the `source_bbox` areas of the two regions.
    /// Falls back to absolute thresholds when a region index is out of bounds.
    pub severity: CollisionSeverity,
}

/// Annotate each [`Collision`] with a [`CollisionKind`] by comparing the
/// [`LayoutRegion`] metadata (row, col, role) at the collision indices.
///
/// `regions` must be the same slice that produced the [`PlacedBox`]es passed to
/// [`detect_collisions`] — `collision.index_a` and `index_b` are indices into it.
/// Out-of-range indices yield [`CollisionKind::Unknown`] with `region_a`/`region_b`
/// set to `None`.
///
/// # Example
///
/// ```rust
/// use harumi::{PlacedBox, detect_collisions, classify_collisions};
///
/// let boxes = vec![
///     PlacedBox::new([0.0, 0.0, 100.0, 50.0]),
///     PlacedBox::new([80.0, 0.0, 100.0, 50.0]),
/// ];
/// let collisions = detect_collisions(&boxes);
/// // With an empty regions slice, indices are out of range → Unknown
/// let classified = classify_collisions(&[], &collisions);
/// assert_eq!(classified.len(), 1);
/// use harumi::CollisionKind;
/// assert_eq!(classified[0].kind, CollisionKind::Unknown);
/// ```
pub fn classify_collisions(
    regions: &[LayoutRegion],
    collisions: &[Collision],
) -> Vec<ClassifiedCollision> {
    collisions
        .iter()
        .map(|c| {
            let ra = regions.get(c.index_a);
            let rb = regions.get(c.index_b);
            let area_a = ra
                .map(|r| r.source_bbox[2] * r.source_bbox[3])
                .unwrap_or(0.0);
            let area_b = rb
                .map(|r| r.source_bbox[2] * r.source_bbox[3])
                .unwrap_or(0.0);
            ClassifiedCollision {
                collision: c.clone(),
                kind: classify_collision_kind(ra, rb),
                region_a: ra.map(|r| r.role.clone()),
                region_b: rb.map(|r| r.role.clone()),
                severity: collision_severity(c.overlap_area, area_a, area_b),
            }
        })
        .collect()
}

pub(super) fn classify_collision_kind(
    ra: Option<&LayoutRegion>,
    rb: Option<&LayoutRegion>,
) -> CollisionKind {
    use CollisionKind::*;

    if matches!(ra.map(|r| &r.role), Some(LayoutRegionRole::HeaderFooter))
        || matches!(rb.map(|r| &r.role), Some(LayoutRegionRole::HeaderFooter))
    {
        return HeaderFooter;
    }

    let row_a = ra.and_then(|r| r.row);
    let row_b = rb.and_then(|r| r.row);
    let col_a = ra.and_then(|r| r.col);
    let col_b = rb.and_then(|r| r.col);

    if let (Some(ra_row), Some(rb_row), Some(ra_col), Some(rb_col)) = (row_a, row_b, col_a, col_b)
        && ra_row == rb_row
        && ra_col == rb_col
    {
        return SameRegion;
    }

    if let (Some(ra_row), Some(rb_row)) = (row_a, row_b)
        && ra_row == rb_row
    {
        return SameRow;
    }

    if let (Some(ra_row), Some(rb_row)) = (row_a, row_b)
        && ra_row.abs_diff(rb_row) == 1
    {
        return AdjacentRow;
    }

    if let (Some(ra_col), Some(rb_col)) = (col_a, col_b)
        && ra_col == rb_col
    {
        return SameColumn;
    }

    Unknown
}
