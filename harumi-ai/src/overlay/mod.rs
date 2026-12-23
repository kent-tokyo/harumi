//! In-place overlay translation with AI layout evaluation.

mod correction;
mod fonts;
mod lines;
mod math;
mod pages;
mod paragraphs;
mod placement;
mod quality;
mod render;
mod translate;

pub(crate) use fonts::uncovered_chars;
pub(crate) use lines::{OverlayLine, OverlayPage, available_width};
pub(crate) use placement::{cover_rect, draw_plan, plan_line};
pub(crate) use quality::compute_page_quality;
pub use render::{translate_pdf_bilingual_full, translate_pdf_overlay_full};
pub(crate) use translate::extract_and_translate;

use correction::*;
use fonts::*;
use lines::*;
use math::*;
use pages::*;
use paragraphs::*;
use placement::*;
use quality::*;
use render::*;

#[cfg(test)]
mod tests;
