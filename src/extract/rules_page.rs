//! Ruled lines of one page, in the same page-local space as extracted text.

use super::collision::VectorRule;
use super::page::{page_geometry, transform_page_point};
use super::streams::page_content_streams;
use super::vector_rules::extract_vector_rules;

pub(crate) fn page_rules(doc: &lopdf::Document, page_id: lopdf::ObjectId) -> Vec<VectorRule> {
    let content = page_content_streams(doc, page_id).join(&b'\n');
    let geometry = page_geometry(doc, page_id);
    let mut rules = extract_vector_rules(&content, 0.0);
    for rule in &mut rules {
        (rule.x1, rule.y1) = transform_page_point(geometry, rule.x1, rule.y1);
        (rule.x2, rule.y2) = transform_page_point(geometry, rule.x2, rule.y2);
    }
    rules
}
