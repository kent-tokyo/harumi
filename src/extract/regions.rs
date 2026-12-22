//! Layout regions and fit planning.

use super::collision::{
    ClassifiedCollision, CollisionSeverity, PlacedBox, SimplePlacement, VectorRule,
    collision_severity, detect_collisions, detect_text_vs_rule_collisions, text_fragment_bounds,
};
use super::grouping::detect_text_columns;
use super::table::extract_table_cells;
use super::types::TextFragment;

/// Classifies the structural role of a [`LayoutRegion`].
///
/// `#[non_exhaustive]` — future variants may be added without a semver break.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum LayoutRegionKind {
    /// A heading at the given level (1 = largest, following the same font-size
    /// thresholds as [`crate::TextChunk`]).
    Heading(u8),
    /// A free-standing paragraph (single-column, non-tabular text block).
    Paragraph,
    /// A cell inside a detected table or form grid.
    TableCell,
    /// Could not be classified with available signals.
    Unknown,
}

/// A detected layout region on a page, with both source-text bounds and the
/// inferred available rectangle for replacement text.
///
/// Obtain via [`extract_layout_regions`].
#[non_exhaustive]
#[derive(Debug, Clone)]
pub struct LayoutRegion {
    /// Structural classification.
    pub kind: LayoutRegionKind,
    /// Functional role in a translation/editing workflow.
    pub role: LayoutRegionRole,
    /// 0-based row index within the detected table/grid (`None` for headings/paragraphs).
    pub row: Option<usize>,
    /// 0-based column index (`None` for headings/paragraphs).
    pub col: Option<usize>,
    /// Concatenated text of all source fragments.
    pub text: String,
    /// Bounding box of the *source* glyphs: `[x, y, width, height]` in PDF points.
    pub source_bbox: [f32; 4],
    /// Inferred *available* area for replacement text: `[x, y, width, height]`.
    ///
    /// Width extends to the start of the next column (or the page edge), not just
    /// to the end of the source glyphs — this is the key difference from `source_bbox`.
    /// Height spans from the current row's ascender down to the next row's ascender
    /// (or a generous estimate for the last row).
    pub usable_rect: [f32; 4],
    /// All source fragments (carry `source_op_*` fields for suppression).
    pub fragments: Vec<TextFragment>,
}

/// Options for [`extract_layout_regions`].
///
/// Construct with `LayoutRegionOptions::default()` and override fields as needed.
#[non_exhaustive]
#[derive(Debug, Clone)]
pub struct LayoutRegionOptions {
    /// Infer `usable_rect` height from the distance to the adjacent row.
    /// Default `true`.
    pub infer_row_heights: bool,
    /// Infer `usable_rect` width from the gap to the next column (or page edge).
    /// When `false`, `usable_rect.width` falls back to `source_bbox.width`.
    /// Default `true`.
    pub infer_column_widths: bool,
    /// Padding in PDF points subtracted from the inferred usable dimensions.
    /// Default `2.0`.
    pub margin: f32,
}

impl Default for LayoutRegionOptions {
    fn default() -> Self {
        Self {
            infer_row_heights: true,
            infer_column_widths: true,
            margin: 2.0,
        }
    }
}

/// Combines a [`LayoutRegion`] with the [`crate::FitResult`] for its planned
/// replacement text and any [`Collision`](crate::Collision)s against neighbouring regions.
///
/// Returned by [`crate::Document::plan_text_for_regions`].
#[non_exhaustive]
#[derive(Debug, Clone)]
pub struct RegionFitPlan {
    /// The layout region being filled.
    pub region: LayoutRegion,
    /// How the replacement text lays out inside `region.usable_rect`.
    pub fit: crate::document::FitResult,
    /// Classified collisions between this region's `fit.used_rect` and other regions
    /// in the same planning batch.  Each entry carries the raw geometric [`Collision`](crate::Collision)
    /// plus a [`CollisionKind`](crate::CollisionKind) and the roles of the two colliding regions.
    pub collisions: Vec<ClassifiedCollision>,
}

/// Type of layout problem found while checking planned replacement text.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayoutIssueKind {
    /// The planned text does not fit inside the target rectangle.
    TextOverflow,
    /// Two planned text rectangles overlap.
    TextCollision,
    /// Planned text intersects an image on the page.
    ImageOverlap,
    /// The planned text rectangle moved too far from the source glyph bounds.
    BboxDrift,
    /// The text was shrunk but remains acceptable.
    AcceptedShrink,
    /// Planned text rectangle overlaps a ruling line or table border.
    TextVsTableBorder,
    /// Planned text overflows its detected table cell boundary.
    TableCellSpillover,
    /// Text appears clipped by the page or clip-box boundary.
    ClippedText,
    /// Same-row label and value pair have a significant baseline difference.
    BaselineMismatch,
    /// Font size is a significant outlier compared to column neighbors.
    FontSizeOutlier,
}

/// Severity of a layout issue.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum LayoutIssueSeverity {
    /// Low-risk issue, usually acceptable for best-effort output.
    Minor,
    /// Visible issue that should be considered for repair.
    Moderate,
    /// Significant issue that should be repaired or escalated.
    Major,
}

impl From<CollisionSeverity> for LayoutIssueSeverity {
    fn from(value: CollisionSeverity) -> Self {
        match value {
            CollisionSeverity::Minor => Self::Minor,
            CollisionSeverity::Moderate => Self::Moderate,
            CollisionSeverity::Major => Self::Major,
        }
    }
}

/// One concrete layout issue in a page-level quality report.
#[non_exhaustive]
#[derive(Debug, Clone)]
pub struct LayoutIssue {
    /// 1-based page number.
    pub page: u32,
    /// Region index within the planning batch.
    pub id: usize,
    /// Problem category.
    pub kind: LayoutIssueKind,
    /// Problem severity.
    pub severity: LayoutIssueSeverity,
    /// Primary issue rectangle, when available.
    pub rect: Option<[f32; 4]>,
    /// Source glyph bounding box for the affected region, when available.
    pub source_rect: Option<[f32; 4]>,
    /// Planned text rectangle for the affected region, when available.
    pub placed_rect: Option<[f32; 4]>,
    /// Overlap area in PDF points², when relevant.
    pub overlap_area: Option<f32>,
    /// Short human-readable diagnostic.
    pub message: String,
}

/// Page-level aggregate quality summary derived from a batch of [`RegionFitPlan`]s.
///
/// Build one with [`PageFitSummary::from_plans`] after calling
/// [`Document::plan_text_for_regions`](crate::Document::plan_text_for_regions) or
/// [`Document::plan_text_for_regions_with_policy`](crate::Document::plan_text_for_regions_with_policy).  Use the summary to decide
/// whether a translated page meets quality gates before writing the final PDF.
///
/// # Example
///
/// ```rust,no_run
/// # use harumi::{Document, PageFitSummary};
/// # fn main() -> harumi::Result<()> {
/// # let doc = Document::from_bytes(&[])?;
/// # let plans = vec![];
/// let summary = PageFitSummary::from_plans(&plans);
/// if summary.collision_count > 0 || summary.overflow_count > 0 {
///     // inspect plans and adjust placement
/// }
/// # Ok(())
/// # }
/// ```
#[non_exhaustive]
#[derive(Debug, Clone)]
pub struct PageFitSummary {
    /// Number of regions where [`FitResult::overflow`](crate::FitResult::overflow) is `true`.
    pub overflow_count: usize,
    /// Number of unique classified collisions across all regions in the batch.
    ///
    /// Each `(index_a, index_b)` pair is counted once, even if it appears in
    /// multiple `RegionFitPlan.collisions` lists.
    pub collision_count: usize,
    /// Number of regions where [`FitResult::status`](crate::FitResult::status) is [`PlacementStatus::Shrunk`](crate::PlacementStatus::Shrunk)
    /// or [`PlacementStatus::ShrunkToMin`](crate::PlacementStatus::ShrunkToMin).
    pub shrunk_count: usize,
    /// The largest [`Collision::overlap_area`](crate::Collision::overlap_area) across all unique collisions, or `0.0`
    /// if there are none.
    pub worst_overlap_area: f32,
    /// The [`Collision::overlap_rect`](crate::Collision::overlap_rect) of the worst (largest-area) collision,
    /// or `None` if there are no collisions.
    pub worst_overlap_rect: Option<[f32; 4]>,
}

impl PageFitSummary {
    /// Compute a summary from a slice of [`RegionFitPlan`]s returned by a planning call.
    pub fn from_plans(plans: &[RegionFitPlan]) -> Self {
        use crate::document::PlacementStatus;
        use std::collections::HashSet;

        let overflow_count = plans.iter().filter(|p| p.fit.overflow()).count();
        let shrunk_count = plans
            .iter()
            .filter(|p| {
                matches!(
                    p.fit.status,
                    PlacementStatus::Shrunk | PlacementStatus::ShrunkToMin
                )
            })
            .count();

        let mut seen: HashSet<(usize, usize)> = HashSet::new();
        let mut worst_area = 0.0_f32;
        let mut worst_rect: Option<[f32; 4]> = None;

        for plan in plans {
            for cc in &plan.collisions {
                let key = (cc.collision.index_a, cc.collision.index_b);
                if seen.insert(key) && cc.collision.overlap_area > worst_area {
                    worst_area = cc.collision.overlap_area;
                    worst_rect = Some(cc.collision.overlap_rect);
                }
            }
        }

        Self {
            overflow_count,
            collision_count: seen.len(),
            shrunk_count,
            worst_overlap_area: worst_area,
            worst_overlap_rect: worst_rect,
        }
    }
}

/// Page-level layout quality report for translated or replacement text.
#[non_exhaustive]
#[derive(Debug, Clone)]
pub struct PageLayoutQuality {
    /// 1-based page number.
    pub page_num: u32,
    /// Backward-compatible aggregate fitting and collision summary.
    pub summary: PageFitSummary,
    /// Detailed issues suitable for debug overlays or AI repair prompts.
    pub issues: Vec<LayoutIssue>,
    /// Number of text overflow issues.
    pub overflow_count: usize,
    /// Number of unique text collision issues.
    pub collision_count: usize,
    /// Number of text-vs-image overlap issues.
    pub image_overlap_count: usize,
    /// Number of source-vs-placed drift issues.
    pub bbox_drift_count: usize,
    /// Worst issue severity on the page, or `None` when no issues were found.
    pub worst_severity: Option<LayoutIssueSeverity>,
}

impl PageLayoutQuality {
    /// Build a quality report from region fit plans and optional image bounding boxes.
    ///
    /// `image_bboxes` are `[x, y, width, height]` rectangles in PDF points, matching
    /// [`crate::Document::page_image_bboxes`].
    pub fn from_plans(page_num: u32, plans: &[RegionFitPlan], image_bboxes: &[[f32; 4]]) -> Self {
        use crate::document::PlacementStatus;
        use std::collections::HashSet;

        let summary = PageFitSummary::from_plans(plans);
        let mut issues = Vec::new();

        for (idx, plan) in plans.iter().enumerate() {
            if plan.fit.overflow()
                || matches!(
                    plan.fit.status,
                    PlacementStatus::Overflow
                        | PlacementStatus::Truncated
                        | PlacementStatus::ShrunkToMin
                )
            {
                let severity = if matches!(
                    plan.fit.status,
                    PlacementStatus::Overflow | PlacementStatus::Truncated
                ) || plan.fit.overflow_vertical
                {
                    LayoutIssueSeverity::Major
                } else {
                    LayoutIssueSeverity::Moderate
                };
                issues.push(LayoutIssue {
                    page: page_num,
                    id: idx,
                    kind: LayoutIssueKind::TextOverflow,
                    severity,
                    rect: Some(plan.fit.used_rect),
                    source_rect: Some(plan.region.source_bbox),
                    placed_rect: Some(plan.fit.used_rect),
                    overlap_area: None,
                    message: "planned text overflows its target rectangle".to_owned(),
                });
            } else if matches!(plan.fit.status, PlacementStatus::Shrunk) {
                issues.push(LayoutIssue {
                    page: page_num,
                    id: idx,
                    kind: LayoutIssueKind::AcceptedShrink,
                    severity: LayoutIssueSeverity::Minor,
                    rect: Some(plan.fit.used_rect),
                    source_rect: Some(plan.region.source_bbox),
                    placed_rect: Some(plan.fit.used_rect),
                    overlap_area: None,
                    message: "text was shrunk to fit".to_owned(),
                });
            }

            let drift = bbox_drift_ratio(plan.region.source_bbox, plan.fit.used_rect);
            if drift > 0.35 {
                let severity = if drift > 1.0 {
                    LayoutIssueSeverity::Major
                } else {
                    LayoutIssueSeverity::Moderate
                };
                issues.push(LayoutIssue {
                    page: page_num,
                    id: idx,
                    kind: LayoutIssueKind::BboxDrift,
                    severity,
                    rect: Some(plan.fit.used_rect),
                    source_rect: Some(plan.region.source_bbox),
                    placed_rect: Some(plan.fit.used_rect),
                    overlap_area: None,
                    message: "planned text moved away from its source bounds".to_owned(),
                });
            }

            for image_rect in image_bboxes {
                if let Some(overlap) = rect_intersection(plan.fit.used_rect, *image_rect) {
                    let overlap_area = rect_area(overlap);
                    let placed_area = rect_area(plan.fit.used_rect);
                    let severity =
                        collision_severity(overlap_area, placed_area, rect_area(*image_rect))
                            .into();
                    issues.push(LayoutIssue {
                        page: page_num,
                        id: idx,
                        kind: LayoutIssueKind::ImageOverlap,
                        severity,
                        rect: Some(overlap),
                        source_rect: Some(plan.region.source_bbox),
                        placed_rect: Some(plan.fit.used_rect),
                        overlap_area: Some(overlap_area),
                        message: "planned text overlaps an image".to_owned(),
                    });
                }
            }
        }

        let mut seen_collisions = HashSet::new();
        for plan in plans {
            for cc in &plan.collisions {
                let key = (cc.collision.index_a, cc.collision.index_b);
                if seen_collisions.insert(key) {
                    issues.push(LayoutIssue {
                        page: page_num,
                        id: cc.collision.index_a,
                        kind: LayoutIssueKind::TextCollision,
                        severity: cc.severity.clone().into(),
                        rect: Some(cc.collision.overlap_rect),
                        source_rect: plans
                            .get(cc.collision.index_a)
                            .map(|p| p.region.source_bbox),
                        placed_rect: plans.get(cc.collision.index_a).map(|p| p.fit.used_rect),
                        overlap_area: Some(cc.collision.overlap_area),
                        message: format!(
                            "planned text collides with region {}",
                            cc.collision.index_b
                        ),
                    });
                }
            }
        }

        let overflow_count = issues
            .iter()
            .filter(|i| i.kind == LayoutIssueKind::TextOverflow)
            .count();
        let collision_count = issues
            .iter()
            .filter(|i| i.kind == LayoutIssueKind::TextCollision)
            .count();
        let image_overlap_count = issues
            .iter()
            .filter(|i| i.kind == LayoutIssueKind::ImageOverlap)
            .count();
        let bbox_drift_count = issues
            .iter()
            .filter(|i| i.kind == LayoutIssueKind::BboxDrift)
            .count();
        let worst_severity = issues.iter().map(|i| i.severity.clone()).max();

        Self {
            page_num,
            summary,
            issues,
            overflow_count,
            collision_count,
            image_overlap_count,
            bbox_drift_count,
            worst_severity,
        }
    }

    /// Like [`from_plans`](Self::from_plans) but also checks placements against
    /// `rules` (ruling lines / table borders) extracted from the page.
    ///
    /// Issues of kind [`LayoutIssueKind::TextVsTableBorder`] are appended for any
    /// placement rectangle that overlaps a [`VectorRule`].
    pub fn from_plans_with_rules(
        page_num: u32,
        plans: &[RegionFitPlan],
        image_bboxes: &[[f32; 4]],
        rules: &[VectorRule],
    ) -> Self {
        let mut quality = Self::from_plans(page_num, plans, image_bboxes);
        let placed_rects: Vec<[f32; 4]> = plans.iter().map(|p| p.fit.used_rect).collect();
        let rule_hits = detect_text_vs_rule_collisions(&placed_rects, rules);
        for (text_idx, _rule_idx, severity) in rule_hits {
            quality.issues.push(LayoutIssue {
                page: page_num,
                id: text_idx,
                kind: LayoutIssueKind::TextVsTableBorder,
                severity: severity.into(),
                rect: plans.get(text_idx).map(|p| p.fit.used_rect),
                source_rect: plans.get(text_idx).map(|p| p.region.source_bbox),
                placed_rect: plans.get(text_idx).map(|p| p.fit.used_rect),
                overlap_area: None,
                message: "planned text overlaps a ruling line or table border".to_owned(),
            });
        }
        if quality
            .worst_severity
            .as_ref()
            .map(|s| s < &LayoutIssueSeverity::Major)
            .unwrap_or(true)
        {
            quality.worst_severity = quality.issues.iter().map(|i| i.severity.clone()).max();
        }
        quality
    }

    /// Build a quality report from externally computed [`SimplePlacement`]s.
    ///
    /// This is the entry point for downstream crates (such as `harumi-ai`) that compute
    /// their own text placements without going through [`crate::Document::plan_text_for_regions`].
    /// Because [`RegionFitPlan`] and [`LayoutRegion`] are `#[non_exhaustive]`, they cannot be
    /// constructed with struct literal syntax; this method accepts the lightweight
    /// [`SimplePlacement`] type instead.
    ///
    /// Checks performed:
    /// - Text/text collision between all `placements`.
    /// - Text/image overlap against `image_bboxes`.
    /// - Text/rule overlap against `rules` (pass `&[]` to skip).
    /// - Overflow flag from each placement.
    pub fn from_simple_placements(
        page_num: u32,
        placements: &[SimplePlacement],
        image_bboxes: &[[f32; 4]],
        rules: &[VectorRule],
    ) -> Self {
        let mut issues = Vec::new();

        let placed_boxes: Vec<PlacedBox> = placements
            .iter()
            .map(|p| PlacedBox::new(p.placed_rect))
            .collect();
        let placed_rects: Vec<[f32; 4]> = placements.iter().map(|p| p.placed_rect).collect();

        // Overflow
        let mut overflow_count = 0usize;
        for p in placements {
            if p.overflow {
                overflow_count += 1;
                issues.push(LayoutIssue {
                    page: page_num,
                    id: p.id,
                    kind: LayoutIssueKind::TextOverflow,
                    severity: LayoutIssueSeverity::Major,
                    rect: Some(p.placed_rect),
                    source_rect: Some(p.source_rect),
                    placed_rect: Some(p.placed_rect),
                    overlap_area: None,
                    message: "placed text overflows its target rectangle".to_owned(),
                });
            }
        }

        // Text/text collisions
        let raw_collisions = detect_collisions(&placed_boxes);
        let mut collision_count = 0usize;
        for col in &raw_collisions {
            let area_a = rect_area(placements[col.index_a].placed_rect);
            let area_b = rect_area(placements[col.index_b].placed_rect);
            let severity: LayoutIssueSeverity =
                collision_severity(col.overlap_area, area_a, area_b).into();
            collision_count += 1;
            issues.push(LayoutIssue {
                page: page_num,
                id: col.index_a,
                kind: LayoutIssueKind::TextCollision,
                severity,
                rect: Some(col.overlap_rect),
                source_rect: placements.get(col.index_a).map(|p| p.source_rect),
                placed_rect: placements.get(col.index_a).map(|p| p.placed_rect),
                overlap_area: Some(col.overlap_area),
                message: format!("placed text collides with placement {}", col.index_b),
            });
        }

        // Text/image overlaps
        let mut image_overlap_count = 0usize;
        for (i, p) in placements.iter().enumerate() {
            for img_rect in image_bboxes {
                if let Some(overlap) = rect_intersection(p.placed_rect, *img_rect) {
                    let overlap_area = rect_area(overlap);
                    let placed_area = rect_area(p.placed_rect);
                    let severity: LayoutIssueSeverity =
                        collision_severity(overlap_area, placed_area, rect_area(*img_rect)).into();
                    image_overlap_count += 1;
                    issues.push(LayoutIssue {
                        page: page_num,
                        id: i,
                        kind: LayoutIssueKind::ImageOverlap,
                        severity,
                        rect: Some(overlap),
                        source_rect: Some(p.source_rect),
                        placed_rect: Some(p.placed_rect),
                        overlap_area: Some(overlap_area),
                        message: "placed text overlaps an image".to_owned(),
                    });
                }
            }
        }

        // Text/rule overlaps
        let rule_hits = detect_text_vs_rule_collisions(&placed_rects, rules);
        for (ti, _ri, severity) in rule_hits {
            issues.push(LayoutIssue {
                page: page_num,
                id: placements.get(ti).map(|p| p.id).unwrap_or(ti),
                kind: LayoutIssueKind::TextVsTableBorder,
                severity: severity.into(),
                rect: placements.get(ti).map(|p| p.placed_rect),
                source_rect: placements.get(ti).map(|p| p.source_rect),
                placed_rect: placements.get(ti).map(|p| p.placed_rect),
                overlap_area: None,
                message: "placed text overlaps a ruling line or table border".to_owned(),
            });
        }

        let worst_severity = issues.iter().map(|i| i.severity.clone()).max();

        let summary = {
            let worst_overlap_area = raw_collisions
                .iter()
                .map(|c| c.overlap_area)
                .fold(0.0_f32, f32::max);
            let worst_overlap_rect = raw_collisions
                .iter()
                .max_by(|a, b| {
                    a.overlap_area
                        .partial_cmp(&b.overlap_area)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .map(|c| c.overlap_rect);
            PageFitSummary {
                overflow_count,
                collision_count,
                shrunk_count: 0,
                worst_overlap_area,
                worst_overlap_rect,
            }
        };

        Self {
            page_num,
            summary,
            issues,
            overflow_count,
            collision_count,
            image_overlap_count,
            bbox_drift_count: 0,
            worst_severity,
        }
    }
}

pub(super) fn rect_area(rect: [f32; 4]) -> f32 {
    if rect.iter().all(|v| v.is_finite()) {
        rect[2].max(0.0) * rect[3].max(0.0)
    } else {
        0.0
    }
}

pub(super) fn rect_intersection(a: [f32; 4], b: [f32; 4]) -> Option<[f32; 4]> {
    if !a.iter().chain(b.iter()).all(|v| v.is_finite()) {
        return None;
    }
    let ax2 = a[0] + a[2];
    let ay2 = a[1] + a[3];
    let bx2 = b[0] + b[2];
    let by2 = b[1] + b[3];
    let x = a[0].max(b[0]);
    let y = a[1].max(b[1]);
    let x2 = ax2.min(bx2);
    let y2 = ay2.min(by2);
    if x2 > x && y2 > y {
        Some([x, y, x2 - x, y2 - y])
    } else {
        None
    }
}

pub(super) fn bbox_drift_ratio(source: [f32; 4], placed: [f32; 4]) -> f32 {
    if !source.iter().chain(placed.iter()).all(|v| v.is_finite()) {
        return 0.0;
    }
    let source_diag = (source[2].powi(2) + source[3].powi(2)).sqrt().max(1.0);
    let source_cx = source[0] + source[2] / 2.0;
    let source_cy = source[1] + source[3] / 2.0;
    let placed_cx = placed[0] + placed[2] / 2.0;
    let placed_cy = placed[1] + placed[3] / 2.0;
    let dist = ((placed_cx - source_cx).powi(2) + (placed_cy - source_cy).powi(2)).sqrt();
    dist / source_diag
}

/// A matched label/value region pair extracted from a form or table layout.
///
/// Returned by [`extract_label_value_pairs`].  Each entry groups one
/// [`LayoutRegionRole::LeftLabel`] region with all [`LayoutRegionRole::RightValue`]
/// siblings that share the same `row` index.
#[non_exhaustive]
#[derive(Debug, Clone)]
pub struct LabelValuePair {
    /// The left-column label region (`role == LeftLabel`).
    pub label: LayoutRegion,
    /// Right-column value regions on the same row (`role == RightValue`).
    /// Ordered by column index (left to right).  Typically one entry, but dense
    /// forms occasionally split a single row into multiple value columns.
    pub values: Vec<LayoutRegion>,
}

/// Pair [`LayoutRegionRole::LeftLabel`] regions with their same-row
/// [`LayoutRegionRole::RightValue`] siblings.
///
/// Pass the slice returned by [`extract_layout_regions`].  Regions without a
/// row index, or lone `RightValue` entries with no matching `LeftLabel`, are
/// silently skipped.
///
/// # Example
///
/// ```rust
/// use harumi::{LayoutRegionOptions, TextFragment, extract_layout_regions, extract_label_value_pairs};
///
/// // (Assuming frags extracted from a form PDF)
/// # let frags: Vec<TextFragment> = vec![];
/// let regions = extract_layout_regions(&frags, 595.0, 842.0, LayoutRegionOptions::default());
/// let pairs = extract_label_value_pairs(&regions);
/// for pair in &pairs {
///     println!("Label: {}  Value: {}", pair.label.text,
///              pair.values.first().map(|v| v.text.as_str()).unwrap_or("—"));
/// }
/// ```
pub fn extract_label_value_pairs(regions: &[LayoutRegion]) -> Vec<LabelValuePair> {
    use std::collections::BTreeMap;

    // Collect labels and values keyed by row index
    let mut labels: BTreeMap<usize, LayoutRegion> = BTreeMap::new();
    let mut values: BTreeMap<usize, Vec<LayoutRegion>> = BTreeMap::new();

    for region in regions {
        let Some(row) = region.row else { continue };
        match region.role {
            LayoutRegionRole::LeftLabel => {
                labels.insert(row, region.clone());
            }
            LayoutRegionRole::RightValue => {
                values.entry(row).or_default().push(region.clone());
            }
            _ => {}
        }
    }

    // Sort each row's values by column index
    for vals in values.values_mut() {
        vals.sort_by_key(|r| r.col.unwrap_or(usize::MAX));
    }

    // Pair labels with their row's values; rows without a label are already absent
    labels
        .into_iter()
        .map(|(row, label)| {
            let vals = values.remove(&row).unwrap_or_default();
            LabelValuePair {
                label,
                values: vals,
            }
        })
        .collect()
}

/// Functional role of a [`LayoutRegion`] in a translation or editing workflow.
///
/// Assigned by [`extract_layout_regions`] based on column position, row siblings,
/// and proximity to the page edge.  Use [`RegionTextFitOptions::for_role`] to get
/// sensible default fitting policies for each role.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayoutRegionRole {
    /// Column-0 cell that has a sibling in a higher column on the same row.
    /// Typically a form label; default policy preserves source baseline and width.
    LeftLabel,
    /// Column ≥ 1 cell that has a col-0 sibling on the same row.
    /// Typically a form value; default policy clamps width to the column zone.
    RightValue,
    /// Single-column or `Paragraph`-kind region.
    ParagraphBody,
    /// Region whose `kind` is [`LayoutRegionKind::Heading`].
    SectionHeading,
    /// Region whose source bbox is within 8 % of the page top or bottom.
    HeaderFooter,
    /// Could not be assigned a more specific role.
    Unknown,
}

/// How to anchor replacement text vertically within a layout region.
///
/// Used in [`RegionTextFitOptions`] / [`crate::Document::plan_text_for_regions_with_policy`].
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BaselinePolicy {
    /// Fit into the source glyph bounding box — preserves the original row baseline.
    /// This is the safest choice for dense fixed-layout forms.
    PreserveSourceBaseline,
    /// Fit into the full `usable_rect` height, top-aligned (v1.10 behaviour).
    TopAlignToRegion,
    /// Centre the source-height slot within `usable_rect`.
    CenterInRegion,
}

/// How to determine the available width for replacement text.
///
/// Used in [`RegionTextFitOptions`] / [`crate::Document::plan_text_for_regions_with_policy`].
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WidthPolicy {
    /// Keep `source_bbox.width` — no expansion beyond the source glyphs.
    SourceLineWidth,
    /// Expand to the full `usable_rect.width` (column gap to the next zone or page edge).
    RegionUsableWidth,
    /// Synonym for [`RegionUsableWidth`](WidthPolicy::RegionUsableWidth); alias for clarity.
    ClampToColumn,
    /// Extend to just before the nearest same-row sibling at a higher column index.
    /// Requires a sibling scan at plan time (O(n) per region).
    ClampBeforeNextRegion,
}

/// Per-region fitting policy for [`crate::Document::plan_text_for_regions_with_policy`].
///
/// Construct with `RegionTextFitOptions::default()` or
/// [`RegionTextFitOptions::for_role`] and override fields as needed.
#[non_exhaustive]
#[derive(Debug, Clone)]
pub struct RegionTextFitOptions {
    /// Vertical placement strategy. Default [`BaselinePolicy::PreserveSourceBaseline`].
    pub baseline: BaselinePolicy,
    /// Horizontal width strategy. Default [`WidthPolicy::SourceLineWidth`].
    pub width: WidthPolicy,
    /// Minimum font size in PDF points. Default `6.0`.
    pub min_font_size: f32,
    /// Maximum number of wrapped lines. `None` = unlimited. Default `None`.
    pub max_lines: Option<usize>,
    /// When `true`, keep the source `x` coordinate; when `false`, align to the column
    /// zone's `x_start`. Default `true`.
    pub preserve_source_x: bool,
}

impl Default for RegionTextFitOptions {
    fn default() -> Self {
        Self {
            baseline: BaselinePolicy::PreserveSourceBaseline,
            width: WidthPolicy::SourceLineWidth,
            min_font_size: 6.0,
            max_lines: None,
            preserve_source_x: true,
        }
    }
}

impl RegionTextFitOptions {
    /// Return sensible defaults for a given [`LayoutRegionRole`].
    ///
    /// Pass `&[]` as the `options` slice to
    /// [`Document::plan_text_for_regions_with_policy`](crate::Document::plan_text_for_regions_with_policy)
    /// to use these role-based defaults automatically for every region.
    pub fn for_role(role: &LayoutRegionRole) -> Self {
        match role {
            LayoutRegionRole::RightValue | LayoutRegionRole::SectionHeading => Self {
                baseline: BaselinePolicy::PreserveSourceBaseline,
                width: WidthPolicy::ClampToColumn,
                preserve_source_x: true,
                ..Self::default()
            },
            LayoutRegionRole::ParagraphBody => Self {
                baseline: BaselinePolicy::TopAlignToRegion,
                width: WidthPolicy::RegionUsableWidth,
                preserve_source_x: false,
                ..Self::default()
            },
            // LeftLabel / HeaderFooter / Unknown → safest defaults (preserve source baseline + width)
            _ => Self::default(),
        }
    }
}

/// Detect layout regions on a page, inferring the usable area for each cell.
///
/// Unlike [`extract_table_cells`], every region carries a `usable_rect` that
/// extends the width to the start of the next column (or the page edge) rather
/// than only to the end of the source glyphs.  This lets downstream translation
/// code call [`crate::Document::fit_text_to_box`] with the full available space
/// instead of fighting the source-text bounding box.
///
/// # Arguments
///
/// * `fragments` — output of [`crate::Document::extract_text_runs`], ideally
///   pre-filtered to the page's visible text.
/// * `page_width` / `page_height` — from [`crate::PageHandle::size`].
/// * `options` — inference knobs; `LayoutRegionOptions::default()` is a good start.
///
/// # Returns
///
/// Regions in reading order (top-to-bottom, left-to-right within each row).
/// Returns an empty `Vec` when `fragments` is empty or `page_width ≤ 0`.
pub fn extract_layout_regions(
    fragments: &[TextFragment],
    page_width: f32,
    page_height: f32,
    options: LayoutRegionOptions,
) -> Vec<LayoutRegion> {
    if fragments.is_empty() || page_width <= 0.0 {
        return vec![];
    }

    // ---- 1. Visible, sorted fragments -----------------------------------------
    let visible: Vec<TextFragment> = fragments
        .iter()
        .filter(|f| !f.invisible && !f.text.trim().is_empty() && f.font_size.is_finite())
        .cloned()
        .collect();
    if visible.is_empty() {
        return vec![];
    }

    // ---- 2. Column detection + usable widths ----------------------------------
    let zones = detect_text_columns(&visible, page_width);
    let col_usable_widths: Vec<f32> = zones
        .iter()
        .enumerate()
        .map(|(i, z)| {
            let right = if i + 1 < zones.len() {
                zones[i + 1].x_start
            } else {
                page_width
            };
            (right - z.x_start - options.margin).max(1.0)
        })
        .collect();

    // ---- 3. Table cell detection ----------------------------------------------
    let cells = extract_table_cells(&visible, page_width, page_height);
    if cells.is_empty() {
        return vec![];
    }

    // ---- 4. Median font size for heading classification ----------------------
    let mut font_sizes: Vec<f32> = visible
        .iter()
        .map(|f| f.font_size)
        .filter(|&fs| (4.0_f32..=48.0).contains(&fs))
        .collect();
    font_sizes.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median_fs = if font_sizes.is_empty() {
        10.0_f32
    } else {
        font_sizes[font_sizes.len() / 2]
    };

    // ---- 5. Row-top map (row_idx → max ascender y in that row) ---------------
    let mut row_top_map: std::collections::BTreeMap<usize, f32> = std::collections::BTreeMap::new();
    for cell in &cells {
        let top = cell
            .fragments
            .iter()
            .filter(|f| f.font_size.is_finite())
            .map(|f| f.y + f.font_size * 0.75)
            .fold(f32::NEG_INFINITY, f32::max);
        if top.is_finite() {
            let entry = row_top_map.entry(cell.row).or_insert(top);
            if top > *entry {
                *entry = top;
            }
        }
    }

    // ---- 5b. Row → column-set map for role detection -------------------------
    let mut row_cols: std::collections::BTreeMap<usize, std::collections::BTreeSet<usize>> =
        std::collections::BTreeMap::new();
    for cell in &cells {
        row_cols.entry(cell.row).or_default().insert(cell.col);
    }

    // ---- 6. Build LayoutRegion per cell --------------------------------------
    let mut regions: Vec<LayoutRegion> = Vec::with_capacity(cells.len());

    for cell in cells {
        let source_bbox = text_fragment_bounds(&cell.fragments).unwrap_or(cell.bbox());

        // --- Horizontal (usable_x, usable_w) ---
        let (usable_x, usable_w) =
            if options.infer_column_widths && cell.col < col_usable_widths.len() {
                (zones[cell.col].x_start, col_usable_widths[cell.col])
            } else {
                (source_bbox[0], source_bbox[2])
            };

        // --- Vertical (usable_y, usable_h) ---
        let (usable_y, usable_h) = if options.infer_row_heights {
            let current_top = row_top_map
                .get(&cell.row)
                .copied()
                .filter(|v| v.is_finite())
                .unwrap_or(source_bbox[1] + source_bbox[3]);
            // Use checked_add to avoid usize overflow when cell.row == usize::MAX.
            let next_top = cell
                .row
                .checked_add(1)
                .and_then(|r| row_top_map.get(&r))
                .copied();
            if let Some(next_top) = next_top {
                let h = (current_top - next_top).max(source_bbox[3]);
                (next_top, h)
            } else {
                // Last row: estimate height = 1.5× source height, floor below source
                let h = (source_bbox[3] * 1.5).max(source_bbox[3]);
                let y = current_top - h;
                (y.max(options.margin), h)
            }
        } else {
            (source_bbox[1], source_bbox[3])
        };

        // --- Kind classification ---
        let avg_fs = {
            let sizes: Vec<f32> = cell
                .fragments
                .iter()
                .map(|f| f.font_size)
                .filter(|fs| fs.is_finite() && *fs > 0.0)
                .collect();
            if sizes.is_empty() {
                median_fs
            } else {
                sizes.iter().sum::<f32>() / sizes.len() as f32
            }
        };
        let ratio = if median_fs > 0.0 {
            avg_fs / median_fs
        } else {
            1.0
        };
        let is_bold = cell.fragments.iter().any(|f| f.is_bold);
        let kind = if ratio >= 1.8 || (ratio >= 1.5 && is_bold) {
            LayoutRegionKind::Heading(1)
        } else if ratio >= 1.5 {
            LayoutRegionKind::Heading(2)
        } else if ratio >= 1.3 {
            LayoutRegionKind::Heading(3)
        } else if ratio >= 1.15 || (ratio >= 1.05 && is_bold) {
            LayoutRegionKind::Heading(4)
        } else if zones.len() <= 1 && cell.col == 0 {
            // Single column without tabular siblings → paragraph
            LayoutRegionKind::Paragraph
        } else {
            LayoutRegionKind::TableCell
        };

        // --- Role classification ---
        let role = match &kind {
            LayoutRegionKind::Heading(_) => LayoutRegionRole::SectionHeading,
            _ => {
                let top_y = source_bbox[1] + source_bbox[3];
                let bot_y = source_bbox[1];
                if page_height > 0.0
                    && top_y.is_finite()
                    && bot_y.is_finite()
                    && (top_y > page_height * 0.92 || bot_y < page_height * 0.08)
                {
                    LayoutRegionRole::HeaderFooter
                } else if let Some(cols) = row_cols.get(&cell.row) {
                    let has_higher = cols.iter().any(|&c| c > cell.col);
                    let has_lower = cols.iter().any(|&c| c < cell.col);
                    if cell.col == 0 && has_higher {
                        LayoutRegionRole::LeftLabel
                    } else if cell.col > 0 && has_lower {
                        LayoutRegionRole::RightValue
                    } else if matches!(kind, LayoutRegionKind::Paragraph) {
                        LayoutRegionRole::ParagraphBody
                    } else {
                        LayoutRegionRole::Unknown
                    }
                } else if matches!(kind, LayoutRegionKind::Paragraph) {
                    LayoutRegionRole::ParagraphBody
                } else {
                    LayoutRegionRole::Unknown
                }
            }
        };

        regions.push(LayoutRegion {
            kind,
            role,
            row: Some(cell.row),
            col: Some(cell.col),
            text: cell.text,
            source_bbox,
            usable_rect: [usable_x, usable_y, usable_w, usable_h],
            fragments: cell.fragments,
        });
    }

    // Sort by (row asc, col asc) — stable reading order
    regions.sort_by_key(|r| (r.row.unwrap_or(usize::MAX), r.col.unwrap_or(usize::MAX)));
    regions
}
