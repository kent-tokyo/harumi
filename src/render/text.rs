//! Text objects and glyph rendering.

use lopdf::{Object, content::Operation};

use super::interp::{Frame, Renderer};

/// Text state parameters (§9.3) carried in the graphics state.
#[derive(Clone, Debug, Default)]
pub(crate) struct TextState {}

impl<'a> Renderer<'a> {
    pub(crate) fn text_op(&mut self, op: &Operation, _frame: Frame<'a>) {
        if matches!(op.operator.as_str(), "Tj" | "TJ" | "'" | "\"") {
            self.warn(Some(&op.operator), "text rendering is not supported yet");
        }
    }

    pub(crate) fn glyph_metrics_op(&mut self, _op: &Operation) {}

    pub(crate) fn ext_gstate_font(&mut self, _value: &Object) {}
}
