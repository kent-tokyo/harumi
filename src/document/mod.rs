//! The [`Document`] type and everything it does to a loaded PDF.

mod audit;
mod batch_replace;
mod bookmarks;
mod dest;
mod extraction;
mod finalize;
pub(crate) mod form_appearance;
mod form_fill;
mod form_tree;
mod forms;
mod fragment_replace;
pub(crate) mod helpers;
mod layout;
mod lifecycle;
mod links;
mod merge;
mod metadata;
mod outline;
mod page;
mod pages;
mod redact;
mod replace_passes;
mod sanitize;
mod save;
pub(crate) mod structure;
mod types;

pub use helpers::{
    GlyphFallbackDiagnostic, GlyphResolution, calculate_text_width, diagnose_font_fallback,
    font_covers_char, glyph_advance_pt, wrap_paragraph,
};
pub use links::{Link, LinkTarget};
pub use outline::OutlineItem;
pub use page::{PageHandle, VerticalAlign};
pub use redact::RedactionReport;
pub use sanitize::{PageLabel, PageLabelStyle, SanitizeReport};
pub use structure::{Annotation, FlattenReport, SaveOptions};
pub use types::{
    AttachmentInfo, BatchEntry, BoxFitOptions, Color, Document, FieldType, FitOptions, FitResult,
    FormField, FragmentReplaceFailureReason, FragmentReplaceOpts, MutationReport, OverflowPolicy,
    PageTextExtraction, PdfMetadata, PlacementStatus, RepairReport, RepairWarning,
    RepairWarningKind, ReplaceOptions, StructureAudit, StructureReport, TextFieldOptions, TextRun,
};

#[cfg(feature = "draw")]
pub use page::DebugOverlayOptions;
